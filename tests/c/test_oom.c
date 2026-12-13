/* Out-of-memory handling of the C API. tests/c/run.sh runs this with
 * AddressSanitizer set up to fail every allocation above 64 MiB
 * (max_allocation_size_mb=64, allocator_may_return_null=1): each call must
 * report ESJSON_E_OUT_OF_MEMORY instead of aborting, leave writers usable
 * and leak nothing (LeakSanitizer). */
#include "esjson.h"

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

/* head + n copies of unit + tail (below the allocation limit). */
static char *repeat(const char *head, const char *unit, size_t n, const char *tail, size_t *len) {
  size_t h = strlen(head), u = strlen(unit), t = strlen(tail);
  *len = h + u * n + t;
  char *s = malloc(*len + 1);
  if (!s) {
    fprintf(stderr, "test input does not fit under the allocation limit\n");
    exit(2);
  }
  memcpy(s, head, h);
  for (size_t i = 0; i < n; i++) memcpy(s + h + i * u, unit, u);
  memcpy(s + h + u * n, tail, t + 1);
  return s;
}

/* A document's nodes grow beyond the limit (12 Mi array items, 16 bytes
 * each) while the input (24 MiB) stays below it. */
static void test_parse(void) {
  size_t len;
  char *json = repeat("[", "0,", 12u << 20, "0]", &len);
  esjson_doc *d = (esjson_doc *)json; /* must be reset to NULL */
  esjson_error err;
  CHECK(esjson_parse(json, len, NULL, &d, &err) == ESJSON_E_OUT_OF_MEMORY);
  CHECK(d == NULL && err.code == ESJSON_E_OUT_OF_MEMORY);
  free(json);
}

/* 12 Mi times "é" (24 MiB) becomes 72 MiB with ensure_ascii. */
static void test_serialize_and_writer(void) {
  size_t len;
  char *json = repeat("[\"", "\xc3\xa9", 12u << 20, "\"]", &len);
  esjson_doc *d = NULL;
  CHECK(esjson_parse(json, len, NULL, &d, NULL) == ESJSON_OK);
  esjson_write_options ascii;
  memset(&ascii, 0, sizeof ascii);
  ascii.struct_size = sizeof ascii;
  ascii.flags = ESJSON_WRITE_ENSURE_ASCII;
  char *out = json; /* must be reset to NULL */
  size_t out_len = 0;
  CHECK(esjson_serialize(d, esjson_doc_root(d), &ascii, &out, &out_len) == ESJSON_E_OUT_OF_MEMORY);
  CHECK(out == NULL);
  /* Without escapes the output has the size of the input: it fits. */
  CHECK(esjson_serialize(d, esjson_doc_root(d), NULL, &out, &out_len) == ESJSON_OK);
  CHECK(out != NULL && out_len == len && memcmp(out, json, len) == 0);
  esjson_free(out);
  esjson_doc_free(d);

  /* The streaming writer: the failed string changes nothing. */
  esjson_writer *w = esjson_writer_new(&ascii);
  CHECK(w != NULL);
  CHECK(esjson_writer_begin_object(w) == ESJSON_OK);
  CHECK(esjson_writer_key(w, json + 2, len - 4) == ESJSON_E_OUT_OF_MEMORY);
  CHECK(esjson_writer_key(w, "k", 1) == ESJSON_OK);
  CHECK(esjson_writer_begin_array(w) == ESJSON_OK);
  CHECK(esjson_writer_int64(w, 1) == ESJSON_OK);
  CHECK(esjson_writer_string(w, json + 2, len - 4) == ESJSON_E_OUT_OF_MEMORY);
  CHECK(esjson_writer_string(w, "\xc3\xa9", 2) == ESJSON_OK);
  CHECK(esjson_writer_end_array(w) == ESJSON_OK);
  CHECK(esjson_writer_end_object(w) == ESJSON_OK);
  out = NULL;
  CHECK(esjson_writer_finish(w, &out, &out_len) == ESJSON_OK);
  CHECK(out != NULL && strcmp(out, "{\"k\":[1,\"\\u00e9\"]}") == 0);
  esjson_free(out);
  esjson_writer_free(w);
  free(json);
}

int main(void) {
  test_parse();
  test_serialize_and_writer();
  if (failures) {
    fprintf(stderr, "%d out-of-memory check(s) failed\n", failures);
    return 1;
  }
  printf("all out-of-memory tests passed\n");
  return 0;
}
