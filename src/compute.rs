//! COMPUTE programs: validation, RPN codec and evaluation.
//!
//! A `COMPUTE` data source carries a COMPUTE program of 1..=19 instructions
//! deriving its PDPs from the PDPs of earlier data sources. RPN is only the
//! on-disk encoding of that program ([`crate::format::RpnNode`]); validation,
//! encoding and evaluation all go through the validated [`ComputeProgram`].

use std::fmt;

use crate::api::ComputeExpression;
use crate::error::Error;
use crate::format::RpnNode;

/// Maximum number of instructions in a COMPUTE program: the on-disk `par`
/// area holds 19 instruction nodes plus `OP_END`.
pub(crate) const MAX_INSTRUCTIONS: usize = 19;

// RRDtool 1.11.0 `rpn_op_en` opcodes used by COMPUTE programs. This is the
// single opcode table for both directions of the RPN codec.
const OP_NUMBER: u8 = 0;
const OP_VARIABLE: u8 = 1;
const OP_ADD: u8 = 8;
const OP_SUBTRACT: u8 = 10;
const OP_MULTIPLY: u8 = 11;
const OP_DIVIDE: u8 = 12;
const OP_GREATER_THAN: u8 = 22;
const OP_IF: u8 = 25;
const OP_IS_UNKNOWN: u8 = 31;

/// Why a COMPUTE program does not satisfy the program rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProgramError {
    /// The program is empty or has more than [`MAX_INSTRUCTIONS`]
    /// instructions.
    Length,
    /// An instruction would pop more values than the program stack holds.
    StackUnderflow,
    /// The program leaves a number of values other than one on the stack.
    StackDepth(usize),
    /// An instruction references the data source that owns the program.
    SelfReference,
    /// An instruction references a data source that is not defined earlier.
    UnavailableReference(String),
    /// A referenced earlier data source index does not fit the on-disk `i16`.
    IndexRange(String),
}

impl fmt::Display for ProgramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length => write!(
                f,
                "COMPUTE program must contain 1..={MAX_INSTRUCTIONS} instructions"
            ),
            Self::StackUnderflow => write!(f, "COMPUTE program has a stack underflow"),
            Self::StackDepth(depth) => {
                write!(f, "COMPUTE program leaves {depth} values on the stack")
            }
            Self::SelfReference => write!(f, "COMPUTE program references its own data source"),
            Self::UnavailableReference(name) => {
                write!(
                    f,
                    "COMPUTE program references unavailable data source '{name}'"
                )
            }
            Self::IndexRange(name) => write!(
                f,
                "COMPUTE program reference '{name}' exceeds the RRDtool on-disk DS index range"
            ),
        }
    }
}

/// Why raw RPN nodes could not be decoded into a COMPUTE program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DecodeError {
    /// A `VARIABLE` node has a negative DS index.
    NegativeIndex,
    /// A `VARIABLE` node references an index outside the earlier data sources.
    ForwardReference,
    /// A node uses an opcode unsupported by the crate.
    UnsupportedOpcode(u8),
    /// The decoded program violates a COMPUTE program rule.
    Program(ProgramError),
}

/// One compiled instruction: data source references resolved to file indices.
#[derive(Debug, Clone, PartialEq)]
enum Instruction {
    Source(usize),
    Constant(i16),
    Add,
    Subtract,
    Multiply,
    Divide,
    IsUnknown,
    GreaterThan,
    If,
}

/// A validated COMPUTE program, ready for encoding or evaluation.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ComputeProgram {
    instructions: Vec<Instruction>,
}

impl ComputeProgram {
    /// Validates the instruction count and stack balance of a COMPUTE
    /// program without data source context (references are not checked).
    pub(crate) fn validate_structure(expression: &[ComputeExpression]) -> Result<(), ProgramError> {
        if expression.is_empty() || expression.len() > MAX_INSTRUCTIONS {
            return Err(ProgramError::Length);
        }
        let mut depth = 0usize;
        for instruction in expression {
            match instruction {
                ComputeExpression::DataSource(_) | ComputeExpression::Constant(_) => {
                    depth += 1;
                }
                ComputeExpression::IsUnknown => {
                    if depth < 1 {
                        return Err(ProgramError::StackUnderflow);
                    }
                }
                ComputeExpression::Add
                | ComputeExpression::Subtract
                | ComputeExpression::Multiply
                | ComputeExpression::Divide
                | ComputeExpression::GreaterThan => {
                    if depth < 2 {
                        return Err(ProgramError::StackUnderflow);
                    }
                    depth -= 1;
                }
                ComputeExpression::If => {
                    if depth < 3 {
                        return Err(ProgramError::StackUnderflow);
                    }
                    depth -= 2;
                }
            }
        }
        if depth != 1 {
            return Err(ProgramError::StackDepth(depth));
        }
        Ok(())
    }

    /// Compiles a typed program against the ordered names of the earlier data
    /// sources (`earlier[index]` is the on-disk DS index of that name).
    pub(crate) fn compile<N: AsRef<str>>(
        expression: &[ComputeExpression],
        owner: &str,
        earlier: &[N],
    ) -> Result<Self, ProgramError> {
        Self::validate_structure(expression)?;
        let mut instructions = Vec::with_capacity(expression.len());
        for node in expression {
            let instruction = match node {
                ComputeExpression::DataSource(name) => {
                    if name == owner {
                        return Err(ProgramError::SelfReference);
                    }
                    let index = earlier
                        .iter()
                        .position(|available| available.as_ref() == name)
                        .ok_or_else(|| ProgramError::UnavailableReference(name.clone()))?;
                    if index > i16::MAX as usize {
                        return Err(ProgramError::IndexRange(name.clone()));
                    }
                    Instruction::Source(index)
                }
                ComputeExpression::Constant(value) => Instruction::Constant(*value),
                ComputeExpression::Add => Instruction::Add,
                ComputeExpression::Subtract => Instruction::Subtract,
                ComputeExpression::Multiply => Instruction::Multiply,
                ComputeExpression::Divide => Instruction::Divide,
                ComputeExpression::GreaterThan => Instruction::GreaterThan,
                ComputeExpression::If => Instruction::If,
                ComputeExpression::IsUnknown => Instruction::IsUnknown,
            };
            instructions.push(instruction);
        }
        Ok(Self { instructions })
    }

    /// Compiles a program already validated by `create` or the file reader,
    /// mapping a violated internal invariant to [`Error::InternalInvariant`].
    pub(crate) fn compile_validated<N: AsRef<str>>(
        expression: &[ComputeExpression],
        owner: &str,
        earlier: &[N],
    ) -> Result<Self, Error> {
        Self::compile(expression, owner, earlier).map_err(|reason| {
            Error::InternalInvariant(format!(
                "validated COMPUTE program for '{owner}' is invalid: {reason}"
            ))
        })
    }

    /// Decodes raw RPN nodes into its validated typed expression (`earlier`
    /// holds the names of earlier data sources).
    pub(crate) fn decode(
        nodes: &[RpnNode],
        owner: &str,
        earlier: &[String],
    ) -> Result<Vec<ComputeExpression>, DecodeError> {
        let mut expression = Vec::with_capacity(nodes.len());
        for node in nodes {
            let instruction = match node.op {
                OP_NUMBER => ComputeExpression::Constant(node.value),
                OP_VARIABLE => {
                    let index =
                        usize::try_from(node.value).map_err(|_| DecodeError::NegativeIndex)?;
                    let name = earlier.get(index).ok_or(DecodeError::ForwardReference)?;
                    ComputeExpression::DataSource(name.clone())
                }
                OP_ADD => ComputeExpression::Add,
                OP_SUBTRACT => ComputeExpression::Subtract,
                OP_MULTIPLY => ComputeExpression::Multiply,
                OP_DIVIDE => ComputeExpression::Divide,
                OP_GREATER_THAN => ComputeExpression::GreaterThan,
                OP_IF => ComputeExpression::If,
                OP_IS_UNKNOWN => ComputeExpression::IsUnknown,
                other => return Err(DecodeError::UnsupportedOpcode(other)),
            };
            expression.push(instruction);
        }
        Self::compile(&expression, owner, earlier).map_err(DecodeError::Program)?;
        Ok(expression)
    }

    /// Encodes the program as RPN nodes (without the trailing `OP_END`, which
    /// belongs to the `format` layout).
    pub(crate) fn encode(&self) -> Vec<RpnNode> {
        self.instructions
            .iter()
            .map(|instruction| match instruction {
                Instruction::Source(index) => RpnNode {
                    op: OP_VARIABLE,
                    value: *index as i16,
                },
                Instruction::Constant(value) => RpnNode {
                    op: OP_NUMBER,
                    value: *value,
                },
                Instruction::Add => RpnNode {
                    op: OP_ADD,
                    value: 0,
                },
                Instruction::Subtract => RpnNode {
                    op: OP_SUBTRACT,
                    value: 0,
                },
                Instruction::Multiply => RpnNode {
                    op: OP_MULTIPLY,
                    value: 0,
                },
                Instruction::Divide => RpnNode {
                    op: OP_DIVIDE,
                    value: 0,
                },
                Instruction::GreaterThan => RpnNode {
                    op: OP_GREATER_THAN,
                    value: 0,
                },
                Instruction::If => RpnNode {
                    op: OP_IF,
                    value: 0,
                },
                Instruction::IsUnknown => RpnNode {
                    op: OP_IS_UNKNOWN,
                    value: 0,
                },
            })
            .collect()
    }

    /// Evaluates the program against the same-step PDP values, indexed by DS
    /// file order. Validation guarantees that the stack never underflows or
    /// exceeds one value per instruction, that the final depth is one, and
    /// that every source index is an earlier DS index, so evaluation is total.
    pub(crate) fn evaluate(&self, pdp_values: &[f64]) -> f64 {
        let mut stack = [0.0f64; MAX_INSTRUCTIONS];
        let mut depth = 0usize;
        for instruction in &self.instructions {
            match instruction {
                Instruction::Source(index) => {
                    stack[depth] = pdp_values[*index];
                    depth += 1;
                }
                Instruction::Constant(value) => {
                    stack[depth] = f64::from(*value);
                    depth += 1;
                }
                Instruction::IsUnknown => {
                    let value = stack[depth - 1];
                    stack[depth - 1] = f64::from(value.is_nan());
                }
                Instruction::Add => {
                    let (left, right) = (stack[depth - 2], stack[depth - 1]);
                    stack[depth - 2] = left + right;
                    depth -= 1;
                }
                Instruction::Subtract => {
                    let (left, right) = (stack[depth - 2], stack[depth - 1]);
                    stack[depth - 2] = left - right;
                    depth -= 1;
                }
                Instruction::Multiply => {
                    let (left, right) = (stack[depth - 2], stack[depth - 1]);
                    stack[depth - 2] = left * right;
                    depth -= 1;
                }
                Instruction::Divide => {
                    let (left, right) = (stack[depth - 2], stack[depth - 1]);
                    stack[depth - 2] = left / right;
                    depth -= 1;
                }
                Instruction::GreaterThan => {
                    let (left, right) = (stack[depth - 2], stack[depth - 1]);
                    stack[depth - 2] = if left.is_nan() || right.is_nan() {
                        f64::NAN
                    } else {
                        f64::from(left > right)
                    };
                    depth -= 1;
                }
                Instruction::If => {
                    let condition = stack[depth - 3];
                    let then = stack[depth - 2];
                    let otherwise = stack[depth - 1];
                    stack[depth - 3] = if condition.is_nan() || condition == 0.0 {
                        otherwise
                    } else {
                        then
                    };
                    depth -= 2;
                }
            }
        }
        stack[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn earlier(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    fn compile(
        expression: &[ComputeExpression],
        owner: &str,
        names: &[&str],
    ) -> Result<ComputeProgram, ProgramError> {
        ComputeProgram::compile(expression, owner, &earlier(names))
    }

    fn evaluate(expression: &[ComputeExpression], values: &[f64]) -> f64 {
        compile(expression, "calc", &["a", "b"])
            .unwrap()
            .evaluate(values)
    }

    #[test]
    fn validate_structure_checks_length_and_stack_balance() {
        assert_eq!(
            ComputeProgram::validate_structure(&[]),
            Err(ProgramError::Length)
        );
        let too_long = vec![ComputeExpression::Constant(1); MAX_INSTRUCTIONS + 1];
        assert_eq!(
            ComputeProgram::validate_structure(&too_long),
            Err(ProgramError::Length)
        );
        let mut max_len = vec![ComputeExpression::Constant(1)];
        for _ in 0..9 {
            max_len.push(ComputeExpression::Constant(1));
            max_len.push(ComputeExpression::Add);
        }
        assert_eq!(max_len.len(), MAX_INSTRUCTIONS);
        assert_eq!(ComputeProgram::validate_structure(&max_len), Ok(()));

        for underflow in [
            vec![ComputeExpression::IsUnknown],
            vec![ComputeExpression::Add],
            vec![ComputeExpression::Constant(1), ComputeExpression::Add],
            vec![ComputeExpression::If],
            vec![ComputeExpression::Constant(1), ComputeExpression::If],
            vec![
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
                ComputeExpression::If,
            ],
        ] {
            assert_eq!(
                ComputeProgram::validate_structure(&underflow),
                Err(ProgramError::StackUnderflow)
            );
        }
        for leaves_two in [
            vec![
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
            ],
            vec![ComputeExpression::Constant(1); 3],
        ] {
            assert_eq!(
                ComputeProgram::validate_structure(&leaves_two),
                Err(ProgramError::StackDepth(leaves_two.len()))
            );
        }
        let if_program = vec![
            ComputeExpression::Constant(1),
            ComputeExpression::Constant(2),
            ComputeExpression::Constant(3),
            ComputeExpression::If,
        ];
        assert_eq!(ComputeProgram::validate_structure(&if_program), Ok(()));
    }

    #[test]
    fn compile_resolves_earlier_data_source_indices() {
        let expression = vec![
            ComputeExpression::DataSource("a".into()),
            ComputeExpression::DataSource("b".into()),
            ComputeExpression::Add,
        ];
        let program = compile(&expression, "calc", &["a", "b"]).unwrap();
        assert_eq!(
            program.encode(),
            vec![
                RpnNode {
                    op: OP_VARIABLE,
                    value: 0,
                },
                RpnNode {
                    op: OP_VARIABLE,
                    value: 1,
                },
                RpnNode {
                    op: OP_ADD,
                    value: 0,
                },
            ]
        );
    }

    #[test]
    fn compile_rejects_invalid_references() {
        let self_ref = [ComputeExpression::DataSource("calc".into())];
        assert_eq!(
            compile(&self_ref, "calc", &["a", "b"]),
            Err(ProgramError::SelfReference)
        );
        let missing = [ComputeExpression::DataSource("missing".into())];
        assert_eq!(
            compile(&missing, "calc", &["a", "b"]),
            Err(ProgramError::UnavailableReference("missing".into()))
        );
        let forward = [ComputeExpression::DataSource("b".into())];
        assert_eq!(
            compile(&forward, "calc", &["a"]),
            Err(ProgramError::UnavailableReference("b".into()))
        );
        assert_eq!(
            compile(&[ComputeExpression::Add], "calc", &["a"]),
            Err(ProgramError::StackUnderflow)
        );
    }

    #[test]
    fn compile_checks_the_on_disk_ds_index_range() {
        let names: Vec<String> = (0..=i16::MAX as usize + 1)
            .map(|index| format!("d{index}"))
            .collect();
        let max = [ComputeExpression::DataSource(format!("d{}", i16::MAX))];
        assert!(ComputeProgram::compile(&max, "calc", &names).is_ok());
        let over = [ComputeExpression::DataSource(format!(
            "d{}",
            i16::MAX as usize + 1
        ))];
        assert_eq!(
            ComputeProgram::compile(&over, "calc", &names),
            Err(ProgramError::IndexRange(format!(
                "d{}",
                i16::MAX as usize + 1
            )))
        );
    }

    #[test]
    fn decode_round_trips_every_supported_opcode() {
        // Valid program exercising every instruction kind.
        let valid = vec![
            ComputeExpression::DataSource("a".into()),
            ComputeExpression::Constant(2),
            ComputeExpression::Add,
            ComputeExpression::Constant(3),
            ComputeExpression::Multiply,
            ComputeExpression::Constant(1),
            ComputeExpression::Subtract,
            ComputeExpression::Constant(2),
            ComputeExpression::Divide,
            ComputeExpression::IsUnknown,
            ComputeExpression::Constant(0),
            ComputeExpression::GreaterThan,
            ComputeExpression::Constant(7),
            ComputeExpression::Constant(9),
            ComputeExpression::If,
        ];
        let encoded = compile(&valid, "calc", &["a"]).unwrap().encode();
        let decoded = ComputeProgram::decode(&encoded, "calc", &earlier(&["a"])).unwrap();
        assert_eq!(decoded, valid);
        assert_eq!(compile(&decoded, "calc", &["a"]).unwrap().encode(), encoded);
        // Negative constants keep their i16 operand through the codec.
        let negative = [ComputeExpression::Constant(-7)];
        let encoded = compile(&negative, "calc", &["a"]).unwrap().encode();
        assert_eq!(encoded[0].value, -7);
        assert_eq!(
            ComputeProgram::decode(&encoded, "calc", &earlier(&["a"])).unwrap(),
            negative
        );
    }

    #[test]
    fn decode_reports_corrupt_rpn_nodes() {
        let names = earlier(&["a"]);
        assert_eq!(
            ComputeProgram::decode(&[], "calc", &names),
            Err(DecodeError::Program(ProgramError::Length))
        );
        assert_eq!(
            ComputeProgram::decode(
                &[RpnNode {
                    op: OP_VARIABLE,
                    value: -1,
                }],
                "calc",
                &names,
            ),
            Err(DecodeError::NegativeIndex)
        );
        assert_eq!(
            ComputeProgram::decode(
                &[RpnNode {
                    op: OP_VARIABLE,
                    value: 1,
                }],
                "calc",
                &names,
            ),
            Err(DecodeError::ForwardReference)
        );
        assert_eq!(
            ComputeProgram::decode(&[RpnNode { op: 99, value: 0 }], "calc", &names,),
            Err(DecodeError::UnsupportedOpcode(99))
        );
        assert_eq!(
            ComputeProgram::decode(
                &[RpnNode {
                    op: OP_ADD,
                    value: 0,
                }],
                "calc",
                &names,
            ),
            Err(DecodeError::Program(ProgramError::StackUnderflow))
        );
    }

    #[test]
    fn evaluate_arithmetic_and_branching_match_the_oracle() {
        let values = [6.0, 2.0];
        assert_eq!(
            evaluate(
                &[
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::Add,
                ],
                &values,
            ),
            8.0
        );
        assert_eq!(
            evaluate(
                &[
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::Subtract,
                ],
                &values,
            ),
            4.0
        );
        assert_eq!(
            evaluate(
                &[
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::Multiply,
                ],
                &values,
            ),
            12.0
        );
        assert_eq!(
            evaluate(
                &[
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::Divide,
                ],
                &values,
            ),
            3.0
        );
        assert_eq!(evaluate(&[ComputeExpression::Constant(-9)], &values), -9.0);
        for (condition, expected) in [(2.0, 10.0), (0.0, 20.0), (f64::NAN, 20.0)] {
            assert_eq!(
                evaluate(
                    &[
                        ComputeExpression::DataSource("a".into()),
                        ComputeExpression::Constant(10),
                        ComputeExpression::Constant(20),
                        ComputeExpression::If,
                    ],
                    &[condition, 0.0],
                ),
                expected
            );
        }
    }

    #[test]
    fn evaluate_if_selects_then_at_stack_depth_above_four() {
        let expression = [
            ComputeExpression::Constant(100),
            ComputeExpression::Constant(200),
            ComputeExpression::Constant(1),
            ComputeExpression::Constant(10),
            ComputeExpression::Constant(20),
            ComputeExpression::If,
            ComputeExpression::Add,
            ComputeExpression::Add,
        ];
        assert_eq!(evaluate(&expression, &[]), 310.0);
    }

    #[test]
    fn evaluate_propagates_unknown_values_and_comparisons() {
        let comparison = [
            ComputeExpression::DataSource("a".into()),
            ComputeExpression::DataSource("b".into()),
            ComputeExpression::GreaterThan,
        ];
        for values in [[f64::NAN, 2.0], [2.0, f64::NAN]] {
            assert!(evaluate(&comparison, &values).is_nan());
        }
        assert_eq!(evaluate(&comparison, &[2.0, 1.0]), 1.0);
        assert_eq!(evaluate(&comparison, &[1.0, 2.0]), 0.0);

        let is_unknown = [
            ComputeExpression::DataSource("a".into()),
            ComputeExpression::IsUnknown,
        ];
        assert_eq!(evaluate(&is_unknown, &[f64::NAN, 0.0]), 1.0);
        assert_eq!(evaluate(&is_unknown, &[5.0, 0.0]), 0.0);

        let arithmetic = [
            ComputeExpression::DataSource("a".into()),
            ComputeExpression::Constant(1),
            ComputeExpression::Multiply,
        ];
        assert!(evaluate(&arithmetic, &[f64::NAN, 2.0]).is_nan());
        assert_eq!(evaluate(&arithmetic, &[5.0, 2.0]), 5.0);

        let unknown_division = [
            ComputeExpression::DataSource("a".into()),
            ComputeExpression::Constant(3),
            ComputeExpression::Divide,
        ];
        assert!(evaluate(&unknown_division, &[f64::NAN, 0.0]).is_nan());
        assert_eq!(evaluate(&unknown_division, &[6.0, 0.0]), 2.0);
    }

    #[test]
    fn program_error_display_covers_every_reason() {
        assert_eq!(
            ProgramError::Length.to_string(),
            "COMPUTE program must contain 1..=19 instructions"
        );
        assert_eq!(
            ProgramError::StackUnderflow.to_string(),
            "COMPUTE program has a stack underflow"
        );
        assert_eq!(
            ProgramError::StackDepth(3).to_string(),
            "COMPUTE program leaves 3 values on the stack"
        );
        assert_eq!(
            ProgramError::SelfReference.to_string(),
            "COMPUTE program references its own data source"
        );
        assert_eq!(
            ProgramError::UnavailableReference("missing".into()).to_string(),
            "COMPUTE program references unavailable data source 'missing'"
        );
        assert_eq!(
            ProgramError::IndexRange("d32768".into()).to_string(),
            "COMPUTE program reference 'd32768' exceeds the RRDtool on-disk DS index range"
        );
    }
}
