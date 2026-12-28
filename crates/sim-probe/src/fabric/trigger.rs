use crate::component::ComponentId;

/// Routes are validated once. Fan-out follows declaration order; no string lookups at runtime.
#[derive(Clone, Debug)]
pub struct TriggerRouter(Vec<Vec<Vec<(ComponentId, u8)>>>);
impl TriggerRouter {
    pub(crate) fn new(component_count: usize) -> Self {
        Self(vec![Vec::new(); component_count])
    }
    pub(crate) fn connect(
        &mut self,
        from: ComponentId,
        source_port: u8,
        to: ComponentId,
        input_port: u8,
    ) {
        let outputs = &mut self.0[from.0];
        let i = usize::from(source_port);
        if outputs.len() <= i {
            outputs.resize_with(i + 1, Vec::new);
        }
        outputs[i].push((to, input_port));
    }
    pub(crate) fn targets(&self, from: ComponentId, port: u8) -> &[(ComponentId, u8)] {
        self.0[from.0]
            .get(usize::from(port))
            .map_or(&[], Vec::as_slice)
    }
}
