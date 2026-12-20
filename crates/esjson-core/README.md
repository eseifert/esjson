# esjson-core

The memory-safe core of [esjson](https://github.com/eseifert/esjson), a drop-in replacement for Python's `json` module: a JSON parser, serializer primitives, a compact DOM and a streaming writer.

* `#![forbid(unsafe_code)]`: there is no `unsafe` anywhere in this crate.
* No runtime dependencies.
* Iterative parsing with an explicit nesting limit, so hostile input cannot exhaust the stack.
* Grammar, error codes and error positions compatible with CPython's `json` module; floats are parsed with Eisel–Lemire and formatted exactly like Python's `repr` (Żmij, a Schubfach variant).

```rust
use esjson_core::{Document, DomOptions, Layout, Node, WriteOptions};

let doc = Document::parse(br#"{"name": "esjson", "tags": [1, 2.5, null]}"#, &DomOptions::default()).unwrap();
let tags = doc.object_find(doc.root(), b"tags").unwrap();
assert_eq!(doc.len(tags), Some(3));
assert_eq!(doc.node(doc.array_get(tags, 1).unwrap()), Some(&Node::Float(2.5)));

let out = doc.serialize(doc.root(), &Layout::COMPACT, &WriteOptions::default()).unwrap();
assert_eq!(out, br#"{"name":"esjson","tags":[1,2.5,null]}"#);
```

For custom value types, implement the `Sink` trait and call `parse()`; this is how the Python binding builds Python objects directly. The C API (`libesjson`) is the [`esjson-capi`](https://crates.io/crates/esjson-capi) crate.

Status: alpha. The Python API of esjson is the stdlib's and stable; the Rust API of this crate may change between 0.x releases.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
