# rrrdb

A standalone Rust library that creates RRD files in the standard `0003`
format, or `0005` when a file contains `DCOUNTER` or `DDERIVE`; `update`
preserves the existing version header. It matches the RRDtool reference
behaviour on the supported perimeter.

## Language

**Oracle**:
RRDtool 1.11.0, the reference implementation used only in tests to validate
**RRD file** compatibility.
_Avoid_: backend, librrd.

**Oracle indistinguishability**:
The requirement that an **RRD file** produced by `rrrdb` cannot be distinguished
from one produced by the **oracle** by the same operations on the supported
perimeter; accepted differences are documented in `docs/differential-tests.md`.
_Avoid_: approximate parity.

**RRD file**:
A binary Round Robin Database file in standard version `0003` or `0005` format
(identical layout). `create` writes `0005` when the file contains a `DCOUNTER`
or `DDERIVE` **data source**, and `0003` otherwise; `update` preserves the
existing version header. Both versions are readable by the **oracle**;
**`javascriptrrd`** accepts `0003` and rejects `0005`.

**Data source (DS)**:
A named input in an **RRD file** with a **data source type** and a heartbeat,
feeding its **RRAs**.
_Avoid_: metric, series.

**Data source type (DST)**:
The rule that converts successive updates of a **data source** into **PDPs**
(`GAUGE`, `DERIVE`, ...).
_Avoid_: metric kind.

**COMPUTE program**:
The ordered instructions attached to a `COMPUTE` **data source** that derive
its **PDPs** from the **PDPs** of earlier **data sources**.
_Note_: public API names (`ComputeExpression`, `DataSourceSpec::expression`)
and existing error messages retain "expression"; "RPN" designates the on-disk
encoding.
_Avoid_: formula, cdef.

**Primary data point (PDP)**:
The value of one **data source** for one step interval, computed from the
updates received in that interval.
_Avoid_: sample.

**Round-robin archive (RRA)**:
A fixed-capacity ring of **CDPs** for a **data source**, defined by a
**consolidation function**, a step count and a row count.
_Avoid_: archive, history.

**Consolidation function (CF)**:
The rule combining **PDPs** into a **CDP** (`AVERAGE`, `MIN`, `MAX`, `LAST`).

**Consolidated data point (CDP)**:
A value stored in an **RRA** for one interval.
_Avoid_: summary point.

**Unknown value (`U`)**:
The RRD representation of a missing or invalid value.

**RPi-Monitor profile**:
The set of **data source** and **RRA** definitions used by the RPi-Monitor 2.13
templates (GAUGE or DERIVE, five AVERAGE RRAs at step 10).
_Avoid_: preset.

**`javascriptrrd`**:
The JavaScript reader embedded in RPi-Monitor 2.13 that reads raw **RRD files**
served by the web server; it is a target consumer of the crate and accepts
`0003` files but rejects `0005` files.
