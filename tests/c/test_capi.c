/* Tests for the C API. Build and run with tests/c/run.sh (ASan + UBSan). */
#include "esjson.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int failures = 0;
#define CHECK(cond)                                                     \
  do {                                                                  \
    if (!(cond)) {                                                      \
      fprintf(stderr, "%s:%d: CHECK failed: %s\n", __FILE__, __LINE__, #cond); \
      failures++;                                                       \
    }                                                                   \
  } while (0)

static esjson_doc *parse(const char *s, const esjson_parse_options *o, esjson_error *e) {
  esjson_doc *d = NULL;
  esjson_parse(s, strlen(s), o, &d, e);
  return d;
}

static void test_parse_and_access(void) {
  const char *src = "{\"name\": \"esjson \\u00e9\", \"n\": [1, -2, 3.5, 123456789012345678901234567890],"
                    " \"ok\": true, \"none\": null, \"nul\": \"a\\u0000b\", \"name\": \"last\"}";
  esjson_error err;
  esjson_doc *d = parse(src, NULL, &err);
  CHECK(d != NULL);
  CHECK(err.code == ESJSON_OK);
  size_t root = esjson_doc_root(d);
  CHECK(esjson_get_type(d, root) == ESJSON_TYPE_OBJECT);
  CHECK(esjson_length(d, root) == 6);

  size_t len = 0;
  const char *key = esjson_object_key(d, root, 0, &len);
  CHECK(key && len == 4 && memcmp(key, "name", 4) == 0);
  size_t name = esjson_object_find(d, root, "name", 4); /* last one wins */
  const char *s = esjson_get_string(d, name, &len);
  CHECK(s && len == 4 && strcmp(s, "last") == 0);
  s = esjson_get_string(d, esjson_object_value(d, root, 0), &len);
  CHECK(s && len == 9 && memcmp(s, "esjson \xc3\xa9", 9) == 0 && s[len] == '\0');

  size_t n = esjson_object_find(d, root, "n", 1);
  CHECK(esjson_get_type(d, n) == ESJSON_TYPE_ARRAY && esjson_length(d, n) == 4);
  int64_t i = 0;
  CHECK(esjson_get_int64(d, esjson_array_get(d, n, 1), &i) == ESJSON_OK && i == -2);
  double f = 0;
  CHECK(esjson_get_double(d, esjson_array_get(d, n, 2), &f) == ESJSON_OK && f == 3.5);
  CHECK(esjson_get_int64(d, esjson_array_get(d, n, 2), &i) == ESJSON_E_TYPE);
  size_t big = esjson_array_get(d, n, 3);
  CHECK(esjson_get_int64(d, big, &i) == ESJSON_E_RANGE);
  s = esjson_get_number_text(d, big, &len);
  CHECK(s && strcmp(s, "123456789012345678901234567890") == 0);

  bool b = false;
  CHECK(esjson_get_bool(d, esjson_object_find(d, root, "ok", 2), &b) == ESJSON_OK && b);
  CHECK(esjson_get_type(d, esjson_object_find(d, root, "none", 4)) == ESJSON_TYPE_NULL);
  s = esjson_get_string(d, esjson_object_find(d, root, "nul", 3), &len);
  CHECK(s && len == 3 && s[1] == '\0');

  /* Out-of-range and wrong-type accesses are reported, never undefined. */
  CHECK(esjson_array_get(d, n, 4) == ESJSON_INVALID_NODE);
  CHECK(esjson_array_get(d, root, 0) == ESJSON_INVALID_NODE);
  CHECK(esjson_get_type(d, (size_t)1 << 40) == ESJSON_TYPE_INVALID);
  CHECK(esjson_get_type(d, ESJSON_INVALID_NODE) == ESJSON_TYPE_INVALID);
  CHECK(esjson_get_string(d, n, &len) == NULL);
  CHECK(esjson_object_find(d, root, "missing", 7) == ESJSON_INVALID_NODE);
  CHECK(esjson_get_int64(d, root, NULL) == ESJSON_E_INVALID_ARGUMENT);
  esjson_doc_free(d);
}

static void test_errors(void) {
  esjson_error err;
  CHECK(parse("[1,\n 2,]", NULL, &err) == NULL);
  CHECK(err.code == ESJSON_E_TRAILING_COMMA_ARRAY && err.offset == 6 && err.line == 2 && err.column == 3);
  CHECK(parse("NaN", NULL, &err) == NULL && err.code == ESJSON_E_EXPECTING_VALUE);
  esjson_parse_options o = {sizeof o, ESJSON_PARSE_ALLOW_NAN, 0, 0};
  esjson_doc *d = parse("NaN", &o, &err);
  double f = 0;
  CHECK(d && esjson_get_double(d, esjson_doc_root(d), &f) == ESJSON_OK && isnan(f));
  esjson_doc_free(d);
  CHECK(parse("\"\\ud800\"", NULL, &err) == NULL && err.code == ESJSON_E_LONE_SURROGATE);
  CHECK(esjson_parse("\"\xff\"", 3, NULL, &d, &err) == ESJSON_E_INVALID_UTF8 && d == NULL);
  o.flags = ESJSON_PARSE_REJECT_DUPLICATE_KEYS;
  CHECK(parse("{\"a\":1,\"a\":2}", &o, &err) == NULL && err.code == ESJSON_E_DUPLICATE_KEY);
  o.flags = 0;
  o.max_depth = 3;
  CHECK(parse("[[[[]]]]", &o, &err) == NULL && err.code == ESJSON_E_DEPTH_LIMIT);
  o.struct_size = 1; /* wrong size: rejected */
  CHECK(esjson_parse("1", 1, &o, &d, &err) == ESJSON_E_INVALID_ARGUMENT);

  /* Hostile nesting is an error, not a stack overflow. */
  size_t deep = 1000000;
  char *buf = malloc(deep);
  memset(buf, '[', deep);
  CHECK(esjson_parse(buf, deep, NULL, &d, &err) == ESJSON_E_DEPTH_LIMIT);
  CHECK(esjson_validate(buf, deep, NULL, &err) == ESJSON_E_DEPTH_LIMIT);
  free(buf);

  CHECK(esjson_parse(NULL, 5, NULL, &d, &err) == ESJSON_E_INVALID_ARGUMENT);
  CHECK(esjson_parse("1", 1, NULL, NULL, &err) == ESJSON_E_INVALID_ARGUMENT);
  CHECK(esjson_validate("{\"a\": [1, 2]}", 13, NULL, NULL) == ESJSON_OK);
  CHECK(strcmp(esjson_status_message(ESJSON_E_EXTRA_DATA), "Extra data") == 0);
  CHECK(strcmp(esjson_status_message(ESJSON_E_OUT_OF_MEMORY), "Out of memory") == 0);
}

static void test_serialize(void) {
  esjson_doc *d = parse("{\"b\": [1, 2.5, \"\\u00e9\\n\"], \"a\": {}}", NULL, NULL);
  char *out = NULL;
  size_t len = 0;
  CHECK(esjson_serialize(d, esjson_doc_root(d), NULL, &out, &len) == ESJSON_OK);
  CHECK(out && strcmp(out, "{\"b\":[1,2.5,\"\xc3\xa9\\n\"],\"a\":{}}") == 0 && len == strlen(out));
  esjson_free(out);

  esjson_write_options w = {sizeof w, ESJSON_WRITE_ENSURE_ASCII | ESJSON_WRITE_SORT_KEYS, "  ", 2, ",", 1, ": ", 2, 0};
  CHECK(esjson_serialize(d, esjson_doc_root(d), &w, &out, &len) == ESJSON_OK);
  CHECK(out && strcmp(out, "{\n  \"a\": {},\n  \"b\": [\n    1,\n    2.5,\n    \"\\u00e9\\n\"\n  ]\n}") == 0);
  esjson_free(out);
  esjson_free(NULL);
  esjson_doc_free(d);
  esjson_doc_free(NULL);
}

static void test_writer(void) {
  esjson_writer *w = esjson_writer_new(NULL);
  CHECK(w != NULL);
  CHECK(esjson_writer_key(w, "x", 1) == ESJSON_E_STATE);
  CHECK(esjson_writer_begin_object(w) == ESJSON_OK);
  CHECK(esjson_writer_int64(w, 1) == ESJSON_E_STATE); /* key required */
  CHECK(esjson_writer_key(w, "list", 4) == ESJSON_OK);
  CHECK(esjson_writer_begin_array(w) == ESJSON_OK);
  CHECK(esjson_writer_int64(w, INT64_MIN) == ESJSON_OK);
  CHECK(esjson_writer_uint64(w, UINT64_MAX) == ESJSON_OK);
  CHECK(esjson_writer_double(w, 0.1) == ESJSON_OK);
  CHECK(esjson_writer_double(w, INFINITY) == ESJSON_E_NONFINITE);
  CHECK(esjson_writer_bool(w, false) == ESJSON_OK);
  CHECK(esjson_writer_null(w) == ESJSON_OK);
  CHECK(esjson_writer_string(w, "q\"\x01", 3) == ESJSON_OK);
  CHECK(esjson_writer_string(w, "\xff", 1) == ESJSON_E_UTF8);
  CHECK(esjson_writer_end_object(w) == ESJSON_E_STATE);
  CHECK(esjson_writer_end_array(w) == ESJSON_OK);
  char *out = NULL;
  size_t len = 0;
  CHECK(esjson_writer_finish(w, &out, &len) == ESJSON_E_STATE && out == NULL); /* incomplete */
  CHECK(esjson_writer_end_object(w) == ESJSON_OK);
  CHECK(esjson_writer_null(w) == ESJSON_E_STATE); /* only one root */
  CHECK(esjson_writer_finish(w, &out, &len) == ESJSON_OK);
  CHECK(out && strcmp(out, "{\"list\":[-9223372036854775808,18446744073709551615,0.1,false,null,\"q\\\"\\u0001\"]}") == 0);
  esjson_free(out);
  esjson_writer_free(w);
  CHECK(esjson_writer_null(NULL) == ESJSON_E_INVALID_ARGUMENT);
}

int main(void) {
  printf("libesjson %s\n", esjson_version());
  test_parse_and_access();
  test_errors();
  test_serialize();
  test_writer();
  if (failures) {
    fprintf(stderr, "%d check(s) failed\n", failures);
    return 1;
  }
  puts("all C API tests passed");
  return 0;
}
