/* Sample on rising edges. Commit slave drives only on falling edges. An ACK
 * occupies a whole ninth clock. A NACK ends transmission until a new START. */
enum { IDLE, RX, ACK_SETUP, ACK_CLOCK, TX, RELEASE, MASTER_ACK };
static int bit_out(Device *d, Twi *b) {
  return drive(d, 1, (b->byte & (0x80u >> b->bits)) ? TB_PART_HIZ : TB_PART_LOW);
}
static int32_t bus(Device *d, uint64_t now, unsigned port, unsigned level) {
  Twi *b = &d->s.bus;
  if (level > 1) {
    b->phase = IDLE;
    return drive(d, 1, TB_PART_HIZ);
  }
  if (port == 1) {
    if (b->sda == level)
      return 0;
    b->sda = level;
    if (b->clk) {
      if (!level) {
        b->phase = RX;
        b->bits = b->byte = b->read = 0;
        b->address = 1;
      } else
        b->phase = IDLE;
    }
    return 0;
  }
  if (b->clk == level)
    return 0;
  b->clk = level;
  if (level) {
    if (b->phase == RX) {
      b->byte = (b->byte << 1) | b->sda;
      if (++b->bits == 8) {
        if (b->address) {
          b->read = b->byte & 1;
          b->ack = ((b->byte >> 1) == ADDRESS) && select_device(d, now, b->read);
          b->address = 0;
        } else {
          b->ack = receive(d, now, b->byte);
          if (b->ack)
            b->count++;
        }
        b->phase = ACK_SETUP;
      }
    } else if (b->phase == TX) {
      if (++b->bits == 8) {
        b->phase = RELEASE;
        b->count++;
      }
    } else if (b->phase == MASTER_ACK)
      b->ack = !b->sda;
    return 0;
  }
  switch (b->phase) {
  case ACK_SETUP:
    b->phase = ACK_CLOCK;
    return drive(d, 1, b->ack ? TB_PART_LOW : TB_PART_HIZ);
  case ACK_CLOCK:
  case MASTER_ACK:
    b->bits = b->byte = 0;
    if (!b->ack) {
      b->phase = IDLE;
      return drive(d, 1, TB_PART_HIZ);
    }
    if (!b->read) {
      b->phase = RX;
      return drive(d, 1, TB_PART_HIZ);
    }
    b->phase = TX;
    b->byte = transmit(d, now);
    return bit_out(d, b);
  case TX:
    return bit_out(d, b);
  case RELEASE:
    b->phase = MASTER_ACK;
    return drive(d, 1, TB_PART_HIZ);
  default:
    return 0;
  }
}
