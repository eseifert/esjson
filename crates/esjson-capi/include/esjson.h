/*
 * esjson.h — C API of libesjson.
 *
 * A fast, memory-safe JSON parser/serializer with a Rust core.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * Conventions
 * -----------
 * - All functions accept NULL pointers and report them as
 *   ESJSON_E_INVALID_ARGUMENT (or return NULL / ESJSON_INVALID_NODE).
 * - No function ever unwinds or aborts on bad input; internal bugs are
 *   reported as ESJSON_E_INTERNAL.
 * - Strings are UTF-8 with an explicit length; they may contain NUL bytes.
 *   Strings returned by the library are additionally NUL terminated.
 * - Nodes of a document are addressed by index (size_t). Every accessor
 *   validates the index, so a bad index can never cause a wild read.
 * - A document is immutable after parsing and may be read from several
 *   threads concurrently. Writers are not thread safe.
 * - Memory returned through `char **out` must be released with esjson_free.
 */
#ifndef ESJSON_H
#define ESJSON_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ------------------------------------------------------------------ status */

typedef int esjson_status;

#define ESJSON_OK 0
/* Parse errors (byte offset in esjson_error.offset). */
#define ESJSON_E_EXPECTING_VALUE 1
#define ESJSON_E_EXPECTING_PROPERTY_NAME 2
#define ESJSON_E_EXPECTING_COLON 3
#define ESJSON_E_EXPECTING_COMMA 4
#define ESJSON_E_TRAILING_COMMA_OBJECT 5
#define ESJSON_E_TRAILING_COMMA_ARRAY 6
#define ESJSON_E_UNTERMINATED_STRING 7
#define ESJSON_E_INVALID_CONTROL_CHAR 8
#define ESJSON_E_INVALID_ESCAPE 9
#define ESJSON_E_INVALID_UNICODE_ESCAPE 10
#define ESJSON_E_EXTRA_DATA 11
#define ESJSON_E_DEPTH_LIMIT 12
#define ESJSON_E_INVALID_UTF8 13
#define ESJSON_E_LONE_SURROGATE 14
#define ESJSON_E_DUPLICATE_KEY 15
#define ESJSON_E_INPUT_TOO_LARGE 16
#define ESJSON_E_NUMBER_TOO_LONG 17
#define ESJSON_E_OUT_OF_MEMORY 18 /* a buffer could not be allocated (parsing or serializing) */
/* API usage errors. */
#define ESJSON_E_INVALID_ARGUMENT 100
#define ESJSON_E_TYPE 101
#define ESJSON_E_RANGE 102
#define ESJSON_E_STATE 103
#define ESJSON_E_NONFINITE 104
#define ESJSON_E_UTF8 105
#define ESJSON_E_DEPTH 106
#define ESJSON_E_INTERNAL 199

/* Static, NUL-terminated description of a status code. */
const char *esjson_status_message(esjson_status code);

/* Library version, e.g. "0.1.0". */
const char *esjson_version(void);

typedef struct esjson_error {
  esjson_status code;
  size_t offset; /* byte offset into the input */
  size_t line;   /* 1-based */
  size_t column; /* 1-based, in characters */
} esjson_error;

/* ------------------------------------------------------------------- parse */

#define ESJSON_PARSE_ALLOW_NAN 1u               /* accept NaN, Infinity, -Infinity */
#define ESJSON_PARSE_ALLOW_CONTROL_CHARS 2u     /* raw control characters in strings */
#define ESJSON_PARSE_ALLOW_LONE_SURROGATES 4u   /* "\ud800" (stored as WTF-8) */
#define ESJSON_PARSE_REJECT_DUPLICATE_KEYS 8u   /* fail on {"a":1,"a":2} */

typedef struct esjson_parse_options {
  size_t struct_size;    /* must be sizeof(esjson_parse_options) */
  uint32_t flags;        /* ESJSON_PARSE_* */
  size_t max_depth;      /* 0 = default (1024) */
  size_t max_int_digits; /* 0 = default (4300) */
} esjson_parse_options;

typedef struct esjson_doc esjson_doc;

#define ESJSON_INVALID_NODE ((size_t)-1)

typedef enum esjson_type {
  ESJSON_TYPE_INVALID = 0,
  ESJSON_TYPE_NULL = 1,
  ESJSON_TYPE_BOOL = 2,
  ESJSON_TYPE_INT = 3, /* integer literal (may exceed int64_t) */
  ESJSON_TYPE_FLOAT = 4,
  ESJSON_TYPE_STRING = 5,
  ESJSON_TYPE_ARRAY = 6,
  ESJSON_TYPE_OBJECT = 7
} esjson_type;

/* Parses `len` bytes (valid UTF-8, strict RFC 8259 by default) into a new
 * document. `opts` and `err` may be NULL. Free with esjson_doc_free. */
esjson_status esjson_parse(const char *data, size_t len, const esjson_parse_options *opts,
                           esjson_doc **out, esjson_error *err);

/* Validates without building a document (no allocation per value). */
esjson_status esjson_validate(const char *data, size_t len, const esjson_parse_options *opts,
                              esjson_error *err);

void esjson_doc_free(esjson_doc *doc);

size_t esjson_doc_root(const esjson_doc *doc);
uint32_t esjson_get_type(const esjson_doc *doc, size_t node); /* esjson_type value */

esjson_status esjson_get_bool(const esjson_doc *doc, size_t node, bool *out);
/* ESJSON_E_RANGE for integers beyond int64_t (see esjson_get_number_text). */
esjson_status esjson_get_int64(const esjson_doc *doc, size_t node, int64_t *out);
/* Floats, and integers converted to double. */
esjson_status esjson_get_double(const esjson_doc *doc, size_t node, double *out);
/* String contents, or NULL if `node` is not a string. Valid until the
 * document is freed. `len` may be NULL. */
const char *esjson_get_string(const esjson_doc *doc, size_t node, size_t *len);
/* Decimal text of an integer that does not fit int64_t, else NULL. */
const char *esjson_get_number_text(const esjson_doc *doc, size_t node, size_t *len);

/* Number of elements/members (0 for scalars). */
size_t esjson_length(const esjson_doc *doc, size_t node);
size_t esjson_array_get(const esjson_doc *doc, size_t node, size_t index);
const char *esjson_object_key(const esjson_doc *doc, size_t node, size_t index, size_t *len);
size_t esjson_object_value(const esjson_doc *doc, size_t node, size_t index);
/* Value of the last member named `key` (O(n)), or ESJSON_INVALID_NODE. */
size_t esjson_object_find(const esjson_doc *doc, size_t node, const char *key, size_t key_len);

/* ------------------------------------------------------------------- write */

#define ESJSON_WRITE_ENSURE_ASCII 1u /* escape all non-ASCII characters */
#define ESJSON_WRITE_ALLOW_NAN 2u    /* write NaN/Infinity instead of failing */
#define ESJSON_WRITE_SORT_KEYS 4u

typedef struct esjson_write_options {
  size_t struct_size; /* must be sizeof(esjson_write_options) */
  uint32_t flags;     /* ESJSON_WRITE_* */
  const char *indent; /* NULL: single line; else unit repeated per level */
  size_t indent_len;
  const char *item_sep; /* NULL: "," */
  size_t item_sep_len;
  const char *key_sep; /* NULL: ":" */
  size_t key_sep_len;
  size_t max_depth; /* 0 = default (1024) */
} esjson_write_options;

/* Serializes `node`; on success *out is a NUL-terminated buffer of *out_len
 * bytes to be released with esjson_free. `opts` may be NULL (compact).
 * ESJSON_E_OUT_OF_MEMORY if the output cannot be allocated. */
esjson_status esjson_serialize(const esjson_doc *doc, size_t node, const esjson_write_options *opts,
                               char **out, size_t *out_len);

void esjson_free(char *p);

/* Streaming writer: can only produce well-formed JSON. Calls in the wrong
 * order return ESJSON_E_STATE and change nothing; so does a call that runs
 * out of memory (ESJSON_E_OUT_OF_MEMORY): the writer stays usable.
 * esjson_writer_new returns NULL on invalid options or out of memory. */
typedef struct esjson_writer esjson_writer;

esjson_writer *esjson_writer_new(const esjson_write_options *opts);
void esjson_writer_free(esjson_writer *w);
esjson_status esjson_writer_null(esjson_writer *w);
esjson_status esjson_writer_bool(esjson_writer *w, bool v);
esjson_status esjson_writer_int64(esjson_writer *w, int64_t v);
esjson_status esjson_writer_uint64(esjson_writer *w, uint64_t v);
esjson_status esjson_writer_double(esjson_writer *w, double v);
esjson_status esjson_writer_string(esjson_writer *w, const char *s, size_t len);
esjson_status esjson_writer_key(esjson_writer *w, const char *s, size_t len);
esjson_status esjson_writer_begin_array(esjson_writer *w);
esjson_status esjson_writer_end_array(esjson_writer *w);
esjson_status esjson_writer_begin_object(esjson_writer *w);
esjson_status esjson_writer_end_object(esjson_writer *w);
/* Takes the finished document (ESJSON_E_STATE if incomplete). On
 * ESJSON_E_OUT_OF_MEMORY the document stays in the writer (retry or free). */
esjson_status esjson_writer_finish(esjson_writer *w, char **out, size_t *out_len);

#ifdef __cplusplus
}
#endif

#endif /* ESJSON_H */
