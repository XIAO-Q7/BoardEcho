use crate::component::ComponentId;

/// Each source owns its level. Shared line state is OR; no NVIC pending state lives here.
#[derive(Clone, Debug)]
pub struct IrqRouter {
    sources: Vec<Vec<bool>>,
    lines: Vec<Vec<(ComponentId, u8)>>,
}
impl IrqRouter {
    pub(crate) fn new(ports: impl Iterator<Item = u8>, line_count: usize) -> Self {
        Self {
            sources: ports.map(|n| vec![false; n as usize]).collect(),
            lines: vec![Vec::new(); line_count],
        }
    }
    pub(crate) fn connect(&mut self, source: ComponentId, port: u8, line: usize) {
        self.lines[line].push((source, port));
    }
    pub(crate) fn set(&mut self, source: ComponentId, port: u8, level: bool) {
        self.sources[source.0][port as usize] = level;
    }
    pub fn level(&self, line: usize) -> Option<bool> {
        Some(
            self.lines
                .get(line)?
                .iter()
                .any(|(s, p)| self.sources[s.0][*p as usize]),
        )
    }
}
