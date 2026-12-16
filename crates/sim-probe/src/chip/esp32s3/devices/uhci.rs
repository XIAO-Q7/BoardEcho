use super::{Devices, UHCI_TIMED};

impl Devices {
    pub(super) fn uhci_flags(&self) -> (u8, bool, bool) {
        let on = self.system.clocked(8);
        let sel = self.uhci.selected();
        let due = sel.count_ones() == 1 && on && {
            let i = sel.trailing_zeros() as usize;
            self.uart_clocked(i)
                && self
                    .uhci
                    .due(&self.uart[i], &self.gdma, self.system.gdma_clocked())
        };
        (sel, on && self.uhci.irq(), due)
    }
    pub(super) fn uhci_update(&mut self) {
        let due;
        (self.uhci_listen, self.uhci_irq, due) = self.uhci_flags();
        self.clock_ports = (self.clock_ports & !UHCI_TIMED) | if due { UHCI_TIMED } else { 0 };
    }
    pub(super) fn uhci_service(&mut self) {
        #[cfg(test)]
        super::super::p8_idle_controls::work(50);
        let i = self.uhci_listen.trailing_zeros() as usize;
        self.uhci.service(
            &mut self.uart[i],
            &mut self.gdma,
            self.system.gdma_clocked(),
        );
        self.uart_pending = self.pending_uarts();
        self.uhci_update();
        self.clock_ports = self.configured_ports();
    }
}
