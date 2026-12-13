# esjson-capi

The C ABI of [esjson](https://github.com/eseifert/esjson): builds `libesjson` (shared and static library) over the memory-safe [`esjson-core`](https://crates.io/crates/esjson-core) parser and serializer.

* A DOM addressed by node indices that are bounds checked on every access: a bad index yields `ESJSON_TYPE_INVALID` or `ESJSON_INVALID_NODE`, never a wild read.
* Serialization of DOM nodes, validation without building anything, and a streaming writer that can only emit well-formed JSON.
* Every function tolerates NULL pointers and never unwinds across the boundary (a panic becomes `ESJSON_E_INTERNAL`).

```c
#include "esjson.h"

esjson_doc *doc = NULL;
esjson_error err;
if (esjson_parse(text, len, NULL, &doc, &err) != ESJSON_OK) {
    fprintf(stderr, "%s at line %zu, column %zu\n",
            esjson_status_message(err.code), err.line, err.column);
    return 1;
}
size_t name = esjson_object_find(doc, esjson_doc_root(doc), "name", 4);
const char *s = esjson_get_string(doc, name, NULL);   /* NULL if not a string */
esjson_doc_free(doc);
```

The header is [`include/esjson.h`](include/esjson.h). `cargo build --release -p esjson-capi` produces `libesjson.so` / `libesjson.dylib` / `esjson.dll` and the static library in `target/release`.

The library also contains the bridge used by the Python package `esjson` (the `esjson_py_*` symbols); it is private and not part of the C API. Python users install esjson from PyPI (`pip install esjson`) instead of using this crate.

Status: alpha. The C API may change between 0.x releases.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
