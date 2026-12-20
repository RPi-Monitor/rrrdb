# Minimal typed public API

Only the typed contract is public (`create`, `create_with_cur_row`, `update`, specs, timestamp/value types, errors and read-state/layout types); engine modules are private. `Error::InvalidSpec` is reserved for caller-input validation and `Error::InternalInvariant` for internal invariant violations.
