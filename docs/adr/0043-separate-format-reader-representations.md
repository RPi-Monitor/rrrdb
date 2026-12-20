# Separate format and reader representations

`format` models the on-disk binary layout (fixed-length fields, C alignment, unknown as its NaN bit pattern) while `reader` models the validated typed API (owned values, `Option` bounds, `DsType`). Conversions stay explicit at read and validation boundaries; unifying the types would conflate two contracts without a functional gain.
