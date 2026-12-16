use crate::component::ComponentId;

/// Routes are validated once. Fan-out follows declaration order; no string lookups at runtime.
#[derive(Clone, Debug)]
pub struct TriggerRouter(Vec<Vec<Vec<(ComponentId, u8)>>>);
impl TriggerRouter {
    pub(crate) fn new(component_count: usize) -> Self {
        Self(vec![vec![Vec::new(); 6]; component_count])
    }
    pub(crate) fn connect(
        &mut self,
        from: ComponentId,
        source_port: u8,
        to: ComponentId,
        input_port: u8,
    ) {
        self.0[from.0][usize::from(source_port)].push((to, input_port));
    }
    pub(crate) fn targets(&self, from: ComponentId, port: u8) -> &[(ComponentId, u8)] {
        &self.0[from.0][usize::from(port)]
    }
}
