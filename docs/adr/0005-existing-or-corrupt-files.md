# Existing or corrupt files

`CreateSpec` requires an explicit `overwrite: bool` choice (there is no default), so deletion policy stays with the calling application: when `false`, `create` refuses to replace an existing file with `Error::FileExists` and leaves the target untouched; when `true`, it replaces the target atomically. Reading a corrupt file returns `Error::CorruptFile`.
