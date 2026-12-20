# Existing or corrupt files

By default `create` refuses to replace an existing file with `Error::FileExists`, and reading a corrupt file returns `Error::CorruptFile`. Replacing an existing file requires the explicit `overwrite` option so that deletion policy stays with the calling application.
