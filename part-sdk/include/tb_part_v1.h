#ifndef TB_PART_V1_H
#define TB_PART_V1_H
#ifdef __cplusplus
extern "C" {
#endif
enum {
  TB_PART_PORT_DIGITAL = 1,
  TB_PART_PORT_ANALOG = 2,
  TB_PART_PORT_SERIAL = 3
};
enum { TB_PART_IN = 1, TB_PART_OUT = 2, TB_PART_INOUT = 3 };
enum {
  TB_PART_LOW = 0,
  TB_PART_HIGH = 1,
  TB_PART_HIZ = 2,
  TB_PART_CONFLICT = 3
};
enum {
  TB_PART_OK = 0,
  TB_PART_ERR_CAPACITY = 1,
  TB_PART_ERR_INVALID = -1,
  TB_PART_ERR_LIMIT = -2,
  TB_PART_ERR_UNSUPPORTED = -3
};
#include <stdint.h>
typedef struct {
  const uint8_t *ptr;
  uint32_t len;
} tb_part_v1_bytes;
typedef struct {
  uint8_t *ptr;
  uint32_t cap;
  uint32_t *used;
} tb_part_v1_out;
typedef struct {
  tb_part_v1_bytes name;
  uint32_t kind,
      direction; /* digital=1, analog=2, serial=3; in=1,out=2,inout=3 */
} tb_part_v1_port;
typedef struct {
  uint32_t abi, size;
  void *ctx; /* private to host, scoped to this instance */
  int32_t (*drive_digital)(void *, uint32_t port, uint32_t level);
  int32_t (*drive_analog)(void *, uint32_t port, int32_t microvolts);
  int32_t (*send_serial)(void *, uint32_t port, tb_part_v1_bytes);
  int32_t (*arm_timer)(void *, uint32_t token, uint64_t deadline_ns);
  int32_t (*cancel_timer)(void *, uint32_t token);
} tb_part_v1_host;
typedef struct {
  uint32_t abi, size, state_version;
  tb_part_v1_bytes id, params_schema_json;
  const tb_part_v1_port *ports;
  uint32_t port_count;
  int32_t (*create)(const tb_part_v1_host *, tb_part_v1_bytes params_json,
                    void **instance);
  void (*destroy)(void *);
  int32_t (*reset)(void *, uint64_t now_ns);
  int32_t (*on_digital)(void *, uint64_t now_ns, uint32_t port, uint32_t level);
  int32_t (*on_analog)(void *, uint64_t now_ns, uint32_t port,
                       int32_t microvolts);
  int32_t (*on_serial)(void *, uint64_t now_ns, uint32_t port,
                       tb_part_v1_bytes);
  int32_t (*on_timer)(void *, uint64_t now_ns, uint32_t token);
  int32_t (*snapshot)(void *, tb_part_v1_out);
  int32_t (*restore)(void *, tb_part_v1_bytes);
  int32_t (*view_json)(void *, tb_part_v1_out);
  /* Optional trailing callback: test size before reading. */
  int32_t (*on_input)(void *instance, uint64_t now_ns,
                      tb_part_v1_bytes input_json);
} tb_part_v1_descriptor;
const tb_part_v1_descriptor *tb_part_v1_get_descriptor(void);
#ifdef __cplusplus
}
#endif
#endif
