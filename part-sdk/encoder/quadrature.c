/* tb-part/1 digital incremental encoder, ideal push-pull, no bounce. */
#include "tb_part_v1.h"
#include <stddef.h>
#define SPAN(x) {(const uint8_t *)(x), sizeof(x)-1}
#define TICK_NS 200000u
static const char schema[]=
  "{\"display_name\":\"Rotary Encoder\",\"widget\":\"telemetry\",\"params\":{},"
  "\"controls\":[{\"kind\":\"button\",\"key\":\"cw\",\"label\":\"CW\"},"
  "{\"kind\":\"button\",\"key\":\"ccw\",\"label\":\"CCW\"}]}";
typedef struct {
  const tb_part_v1_host *host;
  uint8_t phase, delta, left;
} Dial;
static Dial pool[16];
static int32_t create(const tb_part_v1_host *h,tb_part_v1_bytes b,void **out) {
  (void)b;
  for (unsigned i=0;i<16;i++) if(!pool[i].host) {
    pool[i]=(Dial){h,0,1,0}; *out=&pool[i]; return 0;
  }
  return TB_PART_ERR_LIMIT;
}
static void destroy(void *v){ ((Dial*)v)->host=NULL; }
static uint8_t gray(unsigned phase){return phase^(phase>>1);}
static int32_t reset(void *v,uint64_t t){
  (void)t;
  Dial *d=v;const tb_part_v1_host *h=d->host;
  if(d->left && h->cancel_timer(h->ctx,1))return TB_PART_ERR_INVALID;
  d->phase=d->left=0;d->delta=1;
  int32_t rc=h->drive_digital(h->ctx,0,0);
  return rc?rc:h->drive_digital(h->ctx,1,0);
}
static int32_t timer(void *v,uint64_t now,uint32_t token){
  Dial *d=v; const tb_part_v1_host *h=d->host;
  if(token!=1 || !d->left)return 0;
  unsigned before=gray(d->phase);
  d->phase=(d->phase+d->delta)&3;
  unsigned after=gray(d->phase),p=(after^before)==1?0:1;
  int32_t rc=h->drive_digital(h->ctx,p,(after>>p)&1);
  if(rc || !--d->left)return rc;
  return h->arm_timer(h->ctx,1,now+TICK_NS);
}
/* Host serializes an object with a key and scalar value. Match the key field only. */
static int match(tb_part_v1_bytes b,const char *s){
  for(unsigned i=0;i<b.len;i++){
    unsigned j=0;
    while(s[j] && i+j<b.len && b.ptr[i+j]==(uint8_t)s[j])j++;
    if(!s[j])return 1;
  }
  return 0;
}
static int32_t input(void *v,uint64_t now,tb_part_v1_bytes b){
  Dial *d=v;
  if(d->left)return TB_PART_ERR_LIMIT;
  if(match(b,"\"key\":\"cw\""))d->delta=1;
  else if(match(b,"\"key\":\"ccw\""))d->delta=3;
  else return TB_PART_ERR_INVALID;
  int32_t rc=d->host->arm_timer(d->host->ctx,1,now+TICK_NS);
  if(!rc)d->left=4;
  return rc;
}
static int32_t save(void *v,tb_part_v1_out o){
  Dial *d=v;*o.used=3;
  if(!o.ptr || o.cap<3)return TB_PART_ERR_CAPACITY;
  o.ptr[0]=d->phase;o.ptr[1]=d->delta;o.ptr[2]=d->left;return 0;
}
static int32_t restore(void *v,tb_part_v1_bytes b){
  Dial *d=v;
  if(b.len!=3||b.ptr[0]>3||(b.ptr[1]!=1&&b.ptr[1]!=3)||b.ptr[2]>4)return TB_PART_ERR_INVALID;
  d->phase=b.ptr[0];d->delta=b.ptr[1];d->left=b.ptr[2];return 0;
}
static int32_t view(void *v,tb_part_v1_out o){
  Dial *d=v;
  const char *form="{\"A\":a,\"B\":b,\"pending\":c}";
  unsigned bits=gray(d->phase); *o.used=0;
  for(unsigned i=0;form[i];i++){
    char c=form[i];
    if(c=='a')c='0'+(bits&1);
    else if(c=='b')c='0'+(bits>>1);
    else if(c=='c')c='0'+d->left;
    if(o.ptr && i<o.cap)o.ptr[i]=(uint8_t)c;
    (*o.used)++;
  }
  return !o.ptr||*o.used>o.cap?TB_PART_ERR_CAPACITY:0;
}
static const tb_part_v1_port ports[]={
  {SPAN("A"),TB_PART_PORT_DIGITAL,TB_PART_OUT},
  {SPAN("B"),TB_PART_PORT_DIGITAL,TB_PART_OUT}};
static const tb_part_v1_descriptor desc={
  .abi=1,.size=sizeof(desc),.state_version=1,.id=SPAN("quadrature"),
  .params_schema_json=SPAN(schema),.ports=ports,.port_count=2,
  .create=create,.destroy=destroy,.reset=reset,.on_timer=timer,.on_input=input,
  .snapshot=save,.restore=restore,.view_json=view};
const tb_part_v1_descriptor *tb_part_v1_get_descriptor(void){return &desc;}
#include "tb_part_v1_wasm_shim.h"
