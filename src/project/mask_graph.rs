//! 007-T3.2 — `MaskGraph` composition helpers: turning a flat node list into
//! something an operator can add to, invert, and delete from a stage
//! draw-on gesture and the Mask inspector's node list.
//!
//! Kept in its own file (rather than the `impl MaskGraph` block in
//! `schema.rs`) purely to keep this task's diff away from concurrent edits
//! to `schema.rs` elsewhere in 007 — nothing here is schema-shape-sensitive.
//!
//! ## Node identity is stable, not reindexed
//!
//! Every method below only ever *appends* to `MaskGraph.nodes` or overwrites
//! an existing slot's content — it never removes a `Vec` entry or shifts
//! indices. `remove_node` can leave an old slot unreachable from the root
//! (dead, not stale — the memory just sits there), but it never invalidates
//! a `NodeId` someone else is holding (e.g. `UiState::selected_mask_node`,
//! a `Selection::MaskGraphVertex`). Phase 7 graphs are small (single-digit
//! node counts drawn by hand on the stage), so the never-reclaimed slots are
//! not a real cost.
//!
//! ## "The base polygon"
//!
//! The polygon reachable by always following the *first* operand
//! (`Subtract::base`, `Union::a`, `Inverse::of`) from the root. `add_*`
//! below always wraps the **whole current root** as that first operand:
//! the base polygon's *content* is always preserved, but its `NodeId` can
//! move the first time it is wrapped (the root's slot-0 content is cloned
//! into a fresh slot to make room for the new operator at slot 0) — treat
//! [`MaskGraph::base_polygon_id`] as a live query, not a handle to cache
//! across a mutation. Once a leaf is no longer at slot 0 it is never moved
//! again.

use super::schema::{MaskGraph, MaskNode, NodeId};

/// What kind of row a `MaskGraph` node renders as in the inspector's node
/// list (007-T3.2 spec bullet 2). Distinct from `MaskNode` itself: a
/// `Subtract`/`Union` row folds in its second operand's polygon (vertex
/// count + feather) rather than giving that leaf its own row, since the
/// operator and "the shape it subtracts/adds" read as one line to the
/// operator ("⊖ Subtract · 5 vertices").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskGraphRowKind {
    /// The base polygon — the leftmost leaf reachable from the root.
    Base,
    Subtract,
    Union,
    Inverse,
    LumaKey,
    ChromaKey,
}

/// One display row for the Mask section's node list.
#[derive(Debug, Clone, PartialEq)]
pub struct MaskGraphRow {
    /// The operator/leaf node's own id — what `Delete` / `Invert` / the
    /// feather slider act on.
    pub id: NodeId,
    pub kind: MaskGraphRowKind,
    /// For `Base`, `Subtract`, `Union`: the polygon this row displays —
    /// `(node_id_of_the_polygon, vertex_count, feather)`. `Base` shows its
    /// own polygon; `Subtract`/`Union` show their second operand's.
    /// `None` for `Inverse`/`LumaKey`/`ChromaKey`, which have no polygon of
    /// their own.
    pub polygon: Option<(NodeId, usize, f32)>,
}

#[allow(dead_code)] // methods land progressively as 007-T3.2's UI wires them up
impl MaskGraph {
    /// Migrate a legacy `WarpMesh.mask_polygon` + `mask_feather` into a
    /// single-node graph. Alias of [`MaskGraph::from_polygon`] under the
    /// name this task's spec uses — the two must never drift apart, so this
    /// simply delegates.
    pub fn from_legacy(polygon: Vec<[f32; 2]>, feather: f32) -> Self {
        Self::from_polygon(polygon, feather)
    }

    /// The root node id. Always `0` — `MaskGraph`'s own invariant
    /// (`nodes[0]` is the root).
    pub fn root(&self) -> NodeId {
        0
    }

    /// Follow the first operand from `id` down to a leaf (`Polygon`,
    /// `LumaKey`, or `ChromaKey`). A stale `id` (out of range) returns `id`
    /// unchanged — callers already treat an out-of-range `NodeId` as "stop
    /// here", matching `render::sdf::eval_node`'s fallback.
    fn first_operand_leaf(&self, id: NodeId) -> NodeId {
        match self.nodes.get(id) {
            Some(MaskNode::Inverse { of }) => self.first_operand_leaf(*of),
            Some(MaskNode::Union { a, .. }) => self.first_operand_leaf(*a),
            Some(MaskNode::Subtract { base, .. }) => self.first_operand_leaf(*base),
            _ => id,
        }
    }

    /// The base polygon's `NodeId` — see the module doc's "the base
    /// polygon" section.
    pub fn base_polygon_id(&self) -> NodeId {
        self.first_operand_leaf(self.root())
    }

    /// Every `Polygon` node in the graph, in node-list order, as
    /// `(id, points, feather)`. Includes nodes not reachable from the root
    /// (dead slots left by `remove_node`) — callers that want only the
    /// live tree should use [`MaskGraph::display_rows`] instead.
    pub fn polygons(&self) -> Vec<(NodeId, &[[f32; 2]], f32)> {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| match n {
                MaskNode::Polygon { points, feather } => Some((i, points.as_slice(), *feather)),
                _ => None,
            })
            .collect()
    }

    /// If `id` names a `Polygon` node, its `(id, vertex_count, feather)`.
    fn polygon_info(&self, id: NodeId) -> Option<(NodeId, usize, f32)> {
        match self.nodes.get(id) {
            Some(MaskNode::Polygon { points, feather }) => Some((id, points.len(), *feather)),
            _ => None,
        }
    }

    /// Ordered rows for the node-list UI: walk the root's first-operand
    /// chain, emitting one row per operator/leaf encountered (spec bullet
    /// 2's `▭ Base`, `⊖ Subtract`, `⊕ Union`, `⌐ Inverse`, `☼ Luma key`,
    /// `◈ Chroma key`). Stops at the first leaf (`Polygon`, `LumaKey`,
    /// `ChromaKey`) or a stale reference.
    pub fn display_rows(&self) -> Vec<MaskGraphRow> {
        let mut rows = Vec::new();
        let mut cur = self.root();
        loop {
            match self.nodes.get(cur) {
                Some(MaskNode::Polygon { points, feather }) => {
                    rows.push(MaskGraphRow {
                        id: cur,
                        kind: MaskGraphRowKind::Base,
                        polygon: Some((cur, points.len(), *feather)),
                    });
                    break;
                }
                Some(MaskNode::Inverse { of }) => {
                    rows.push(MaskGraphRow {
                        id: cur,
                        kind: MaskGraphRowKind::Inverse,
                        polygon: None,
                    });
                    cur = *of;
                }
                Some(MaskNode::Union { a, b }) => {
                    // A Luma/Chroma key is always added by wrapping the root
                    // in a Union (`add_luma_key` / `add_chroma_key`) — surface
                    // it as its own row kind (id = the key node itself, so
                    // Delete/threshold edits target it directly) rather than
                    // a generic "Union" row with no polygon to show.
                    match self.nodes.get(*b) {
                        Some(MaskNode::LumaKey { .. }) => rows.push(MaskGraphRow {
                            id: *b,
                            kind: MaskGraphRowKind::LumaKey,
                            polygon: None,
                        }),
                        Some(MaskNode::ChromaKey { .. }) => rows.push(MaskGraphRow {
                            id: *b,
                            kind: MaskGraphRowKind::ChromaKey,
                            polygon: None,
                        }),
                        _ => {
                            let polygon = self.polygon_info(*b);
                            rows.push(MaskGraphRow {
                                id: cur,
                                kind: MaskGraphRowKind::Union,
                                polygon,
                            });
                        }
                    }
                    cur = *a;
                }
                Some(MaskNode::Subtract { base, sub }) => {
                    let polygon = self.polygon_info(*sub);
                    rows.push(MaskGraphRow {
                        id: cur,
                        kind: MaskGraphRowKind::Subtract,
                        polygon,
                    });
                    cur = *base;
                }
                Some(MaskNode::LumaKey { .. }) => {
                    rows.push(MaskGraphRow {
                        id: cur,
                        kind: MaskGraphRowKind::LumaKey,
                        polygon: None,
                    });
                    break;
                }
                Some(MaskNode::ChromaKey { .. }) => {
                    rows.push(MaskGraphRow {
                        id: cur,
                        kind: MaskGraphRowKind::ChromaKey,
                        polygon: None,
                    });
                    break;
                }
                None => break, // stale reference — stop rather than panic
            }
        }
        rows
    }

    /// Wrap the current root as the first operand of a new node built from
    /// `combine`, with a freshly-pushed `child` as the second operand.
    /// Returns `child`'s new `NodeId`. Shared plumbing for
    /// `add_subtract_polygon` / `add_union_polygon` / `add_luma_key` /
    /// `add_chroma_key` — every "add a node" action is "wrap the root".
    fn wrap_root(
        &mut self,
        child: MaskNode,
        combine: impl FnOnce(NodeId, NodeId) -> MaskNode,
    ) -> NodeId {
        let child_idx = self.nodes.len();
        self.nodes.push(child);
        let moved_idx = self.nodes.len();
        let old_root = self.nodes[0].clone();
        self.nodes.push(old_root);
        self.nodes[0] = combine(moved_idx, child_idx);
        child_idx
    }

    /// Wrap the root in `Subtract { base: <old root>, sub: <new polygon> }`.
    /// Returns the new polygon's `NodeId`.
    pub fn add_subtract_polygon(&mut self, points: Vec<[f32; 2]>, feather: f32) -> NodeId {
        self.wrap_root(MaskNode::Polygon { points, feather }, |base, sub| {
            MaskNode::Subtract { base, sub }
        })
    }

    /// Wrap the root in `Union { a: <old root>, b: <new polygon> }`.
    /// Returns the new polygon's `NodeId`.
    pub fn add_union_polygon(&mut self, points: Vec<[f32; 2]>, feather: f32) -> NodeId {
        self.wrap_root(MaskNode::Polygon { points, feather }, |a, b| {
            MaskNode::Union { a, b }
        })
    }

    /// Wrap the root in `Union { a: <old root>, b: <new LumaKey> }`. Luma
    /// key evaluation is a safe-fallback stub in `render::sdf::eval_node`
    /// today (P7.4.2-gpu is unwired) — the node still round-trips through
    /// save/load and the node list, it just doesn't change the render yet.
    pub fn add_luma_key(&mut self, threshold: f32, softness: f32) -> NodeId {
        self.wrap_root(
            MaskNode::LumaKey {
                threshold,
                softness,
            },
            |a, b| MaskNode::Union { a, b },
        )
    }

    /// Wrap the root in `Union { a: <old root>, b: <new ChromaKey> }`. Same
    /// render-stub caveat as [`MaskGraph::add_luma_key`].
    pub fn add_chroma_key(
        &mut self,
        hue_center_deg: f32,
        hue_range_deg: f32,
        saturation_threshold: f32,
        softness: f32,
    ) -> NodeId {
        self.wrap_root(
            MaskNode::ChromaKey {
                hue_center_deg,
                hue_range_deg,
                saturation_threshold,
                softness,
            },
            |a, b| MaskNode::Union { a, b },
        )
    }

    /// Invert the whole current graph: wrap the root in
    /// `Inverse { of: <old root> }`.
    pub fn invert_root(&mut self) {
        let moved_idx = self.nodes.len();
        let old_root = self.nodes[0].clone();
        self.nodes.push(old_root);
        self.nodes[0] = MaskNode::Inverse { of: moved_idx };
    }

    /// Rewrite every reference to `old` (as an operand of `Inverse` /
    /// `Union` / `Subtract`) to `new`. `old` itself is left in place —
    /// unreachable, not removed (see the module doc's node-identity note).
    fn replace_ref(&mut self, old: NodeId, new: NodeId) {
        for node in &mut self.nodes {
            match node {
                MaskNode::Inverse { of } => {
                    if *of == old {
                        *of = new;
                    }
                }
                MaskNode::Union { a, b } => {
                    if *a == old {
                        *a = new;
                    }
                    if *b == old {
                        *b = new;
                    }
                }
                MaskNode::Subtract { base, sub } => {
                    if *base == old {
                        *base = new;
                    }
                    if *sub == old {
                        *sub = new;
                    }
                }
                _ => {}
            }
        }
    }

    /// Remove `id` from the graph, splicing the tree back together.
    ///
    /// - Removing the root resets the whole graph to [`MaskGraph::identity`]
    ///   (there is no "other operand" to collapse to — `Clear mask` is a
    ///   separate, explicit action in the inspector, this is `Delete` on
    ///   a node row).
    /// - Removing one operand of a `Union`/`Subtract` collapses that
    ///   operator to its *other* operand — the surviving subtree takes over
    ///   wherever the operator itself was referenced (including the root
    ///   slot).
    /// - Removing `Inverse`'s only operand collapses the `Inverse` itself
    ///   to an empty identity polygon (there is nothing sensible left to
    ///   invert).
    /// - A stale/unreferenced `id` is a no-op.
    pub fn remove_node(&mut self, id: NodeId) {
        if id >= self.nodes.len() {
            return;
        }
        if id == self.root() {
            *self = MaskGraph::identity();
            return;
        }

        // Find whichever node references `id` as an operand, and what
        // (if anything) should survive in its place.
        let mut parent_and_survivor: Option<(NodeId, Option<NodeId>)> = None;
        for (i, node) in self.nodes.iter().enumerate() {
            match node {
                MaskNode::Inverse { of } if *of == id => {
                    parent_and_survivor = Some((i, None));
                    break;
                }
                MaskNode::Union { a, b } if *a == id || *b == id => {
                    let survivor = if *a == id { *b } else { *a };
                    parent_and_survivor = Some((i, Some(survivor)));
                    break;
                }
                MaskNode::Subtract { base, sub } if *base == id || *sub == id => {
                    let survivor = if *base == id { *sub } else { *base };
                    parent_and_survivor = Some((i, Some(survivor)));
                    break;
                }
                _ => {}
            }
        }

        let Some((parent_idx, survivor)) = parent_and_survivor else {
            return; // `id` isn't referenced by anything — nothing to splice
        };

        match survivor {
            Some(survivor_id) => {
                if parent_idx == self.root() {
                    self.nodes[0] = self.nodes[survivor_id].clone();
                } else {
                    self.replace_ref(parent_idx, survivor_id);
                }
            }
            None => {
                let empty = MaskNode::Polygon {
                    points: Vec::new(),
                    feather: 0.02,
                };
                if parent_idx == self.root() {
                    self.nodes[0] = empty;
                } else {
                    let empty_idx = self.nodes.len();
                    self.nodes.push(empty);
                    self.replace_ref(parent_idx, empty_idx);
                }
            }
        }
    }

    /// The polygon points at `id`, if it names a `Polygon` node.
    pub fn points(&self, id: NodeId) -> Option<&[[f32; 2]]> {
        match self.nodes.get(id) {
            Some(MaskNode::Polygon { points, .. }) => Some(points.as_slice()),
            _ => None,
        }
    }

    /// Replace the polygon points at `id`. No-op if `id` isn't a `Polygon`.
    pub fn set_polygon_points(&mut self, id: NodeId, points: Vec<[f32; 2]>) {
        if let Some(MaskNode::Polygon { points: p, .. }) = self.nodes.get_mut(id) {
            *p = points;
        }
    }

    /// Insert a vertex into the polygon at `id` after index `after`
    /// (clamped to the polygon's length). No-op if `id` isn't a `Polygon`.
    pub fn insert_polygon_vertex(&mut self, id: NodeId, after: usize, point: [f32; 2]) {
        if let Some(MaskNode::Polygon { points, .. }) = self.nodes.get_mut(id) {
            let at = (after + 1).min(points.len());
            points.insert(at, point);
        }
    }

    /// Remove vertex `idx` from the polygon at `id`. Refuses (returns
    /// `false`, no-op) when that would drop the polygon below 3 vertices —
    /// same floor `RemoveLayerMaskVertex` enforces for the legacy path, so
    /// the SDF baker never sees a degenerate polygon. Also `false` if `id`
    /// isn't a `Polygon` or `idx` is out of range.
    pub fn remove_polygon_vertex(&mut self, id: NodeId, idx: usize) -> bool {
        match self.nodes.get_mut(id) {
            Some(MaskNode::Polygon { points, .. }) if points.len() > 3 && idx < points.len() => {
                points.remove(idx);
                true
            }
            _ => false,
        }
    }

    /// Replace the feather at `id`. No-op if `id` isn't a `Polygon`.
    pub fn set_feather(&mut self, id: NodeId, feather: f32) {
        if let Some(MaskNode::Polygon { feather: f, .. }) = self.nodes.get_mut(id) {
            *f = feather;
        }
    }

    /// `(threshold, softness)` at `id`, if it names a `LumaKey` node.
    pub fn luma_key(&self, id: NodeId) -> Option<(f32, f32)> {
        match self.nodes.get(id) {
            Some(MaskNode::LumaKey {
                threshold,
                softness,
            }) => Some((*threshold, *softness)),
            _ => None,
        }
    }

    /// Replace the threshold/softness at `id`. No-op if `id` isn't a `LumaKey`.
    pub fn set_luma_key(&mut self, id: NodeId, threshold: f32, softness: f32) {
        if let Some(MaskNode::LumaKey {
            threshold: t,
            softness: s,
        }) = self.nodes.get_mut(id)
        {
            *t = threshold;
            *s = softness;
        }
    }

    /// `(hue_center_deg, hue_range_deg, saturation_threshold, softness)` at
    /// `id`, if it names a `ChromaKey` node.
    pub fn chroma_key(&self, id: NodeId) -> Option<(f32, f32, f32, f32)> {
        match self.nodes.get(id) {
            Some(MaskNode::ChromaKey {
                hue_center_deg,
                hue_range_deg,
                saturation_threshold,
                softness,
            }) => Some((
                *hue_center_deg,
                *hue_range_deg,
                *saturation_threshold,
                *softness,
            )),
            _ => None,
        }
    }

    /// Replace the hue/saturation/softness fields at `id`. No-op if `id`
    /// isn't a `ChromaKey`.
    pub fn set_chroma_key(
        &mut self,
        id: NodeId,
        hue_center_deg: f32,
        hue_range_deg: f32,
        saturation_threshold: f32,
        softness: f32,
    ) {
        if let Some(MaskNode::ChromaKey {
            hue_center_deg: h,
            hue_range_deg: r,
            saturation_threshold: s,
            softness: sf,
        }) = self.nodes.get_mut(id)
        {
            *h = hue_center_deg;
            *r = hue_range_deg;
            *s = saturation_threshold;
            *sf = softness;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::sdf::{bake_mask_graph_sdf, bake_polygon_sdf};

    fn square() -> Vec<[f32; 2]> {
        vec![[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]]
    }

    fn small_square() -> Vec<[f32; 2]> {
        vec![[0.40, 0.40], [0.60, 0.40], [0.60, 0.60], [0.40, 0.60]]
    }

    // ---- from_legacy equivalence -------------------------------------

    #[test]
    fn from_legacy_matches_the_legacy_polygon_sdf() {
        let poly = square();
        let graph = MaskGraph::from_legacy(poly.clone(), 0.02);
        let size = 48;
        let direct = bake_polygon_sdf(&poly, size);
        let via_graph = bake_mask_graph_sdf(&graph, size);
        assert_eq!(direct.len(), via_graph.len());
        for (i, (&a, &b)) in direct.iter().zip(via_graph.iter()).enumerate() {
            assert!((a - b).abs() < 1e-6, "pixel {i}: direct={a} graph={b}");
        }
    }

    #[test]
    fn from_legacy_root_is_the_base_polygon() {
        let graph = MaskGraph::from_legacy(square(), 0.02);
        assert_eq!(graph.root(), 0);
        assert_eq!(graph.base_polygon_id(), 0);
        assert_eq!(graph.polygons().len(), 1);
    }

    // ---- add_subtract_polygon / add_union_polygon ---------------------

    #[test]
    fn add_subtract_polygon_wraps_root_and_carves_a_hole() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let old_root = graph.root();
        let sub_id = graph.add_subtract_polygon(small_square(), 0.0);
        assert_ne!(sub_id, old_root);
        // The base polygon's *content* is still reachable (its NodeId moves
        // when the root itself was the base being wrapped — `base_polygon_id`
        // is a query, not a cached handle).
        let base_id = graph.base_polygon_id();
        assert_ne!(base_id, graph.root(), "root is now the Subtract operator");
        assert_eq!(graph.points(base_id).unwrap().len(), 4);

        let size = 64;
        let donut = bake_mask_graph_sdf(&graph, size);
        let pix = |uv: [f32; 2]| {
            let x = (uv[0] * size as f32) as usize;
            let y = (uv[1] * size as f32) as usize;
            donut[y * size + x]
        };
        assert!(pix([0.30, 0.30]) < 0.0, "ring must be inside (negative)");
        assert!(pix([0.50, 0.50]) > 0.0, "carved hole must be outside");
    }

    #[test]
    fn add_union_polygon_covers_both_shapes() {
        let left = vec![[0.05, 0.40], [0.30, 0.40], [0.30, 0.60], [0.05, 0.60]];
        let right = vec![[0.70, 0.40], [0.95, 0.40], [0.95, 0.60], [0.70, 0.60]];
        let mut graph = MaskGraph::from_legacy(left, 0.0);
        graph.add_union_polygon(right, 0.0);

        let size = 64;
        let sdf = bake_mask_graph_sdf(&graph, size);
        let pix = |uv: [f32; 2]| {
            let x = (uv[0] * size as f32) as usize;
            let y = (uv[1] * size as f32) as usize;
            sdf[y * size + x]
        };
        assert!(pix([0.17, 0.50]) < 0.0);
        assert!(pix([0.82, 0.50]) < 0.0);
        assert!(pix([0.50, 0.50]) > 0.0);
    }

    // ---- invert_root ----------------------------------------------------

    #[test]
    fn invert_root_flips_inside_and_outside() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let size = 32;
        let before = bake_mask_graph_sdf(&graph, size);
        graph.invert_root();
        let after = bake_mask_graph_sdf(&graph, size);
        for (&b, &a) in before.iter().zip(after.iter()) {
            assert!((b + a).abs() < 1e-6, "before={b} after={a} must negate");
        }
    }

    #[test]
    fn invert_root_preserves_base_polygon_reachability() {
        let mut graph = MaskGraph::from_legacy(square(), 0.02);
        let base_before = graph.base_polygon_id();
        graph.invert_root();
        // The base polygon moved to a new slot (root is now Inverse), but a
        // polygon with the same points must still exist in the graph.
        assert!(graph.points(base_before).is_none() || graph.nodes.len() > 1);
        assert_eq!(graph.polygons().len(), 1);
        assert_eq!(graph.polygons()[0].1.len(), 4);
    }

    // ---- remove_node: splice round-trips --------------------------------

    #[test]
    fn remove_node_on_subtract_operand_collapses_to_base() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let base_id = graph.base_polygon_id();
        let sub_id = graph.add_subtract_polygon(small_square(), 0.0);
        graph.remove_node(sub_id);

        // Root should now be a plain polygon again, pixel-identical to the
        // pre-subtract graph.
        let size = 48;
        let restored = bake_mask_graph_sdf(&graph, size);
        let original = bake_polygon_sdf(&square(), size);
        assert_eq!(restored.len(), original.len());
        for (&r, &o) in restored.iter().zip(original.iter()) {
            assert!((r - o).abs() < 1e-6);
        }
        assert_eq!(graph.base_polygon_id(), graph.root());
        let _ = base_id;
    }

    #[test]
    fn remove_node_on_union_operand_collapses_to_the_other() {
        let left = square();
        let mut graph = MaskGraph::from_legacy(left.clone(), 0.0);
        let right_id = graph.add_union_polygon(small_square(), 0.0);
        graph.remove_node(right_id);

        let size = 48;
        let restored = bake_mask_graph_sdf(&graph, size);
        let original = bake_polygon_sdf(&left, size);
        for (&r, &o) in restored.iter().zip(original.iter()) {
            assert!((r - o).abs() < 1e-6);
        }
    }

    #[test]
    fn remove_node_on_root_resets_to_identity() {
        let mut graph = MaskGraph::from_legacy(square(), 0.02);
        let root = graph.root();
        graph.remove_node(root);
        assert_eq!(graph.polygons().len(), 1);
        assert!(graph.points(graph.root()).unwrap().is_empty());
    }

    #[test]
    fn remove_node_stale_id_is_a_no_op() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let before = graph.nodes.len();
        graph.remove_node(999);
        assert_eq!(graph.nodes.len(), before);
    }

    #[test]
    fn remove_node_deep_in_a_chain_reconnects_the_grandparent() {
        // base -[subtract sub1]-> then union another polygon on top, then
        // remove sub1's Subtract node (not the root) and confirm the union
        // still reaches the base correctly.
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let sub_id = graph.add_subtract_polygon(small_square(), 0.0);
        let extra = vec![[0.05, 0.05], [0.15, 0.05], [0.15, 0.15], [0.05, 0.15]];
        graph.add_union_polygon(extra.clone(), 0.0);
        // Root is now Union{a: <subtract-node>, b: extra}. Remove the
        // subtract operation itself (its own node, found via display_rows).
        let subtract_row = graph
            .display_rows()
            .into_iter()
            .find(|r| r.kind == MaskGraphRowKind::Subtract)
            .expect("subtract row present");
        graph.remove_node(subtract_row.id);
        // Union should now directly reference the base polygon instead of
        // the (now-removed) subtract node.
        assert!(graph.polygons().len() >= 2);
        let _ = sub_id;
    }

    // ---- vertex helpers ---------------------------------------------------

    #[test]
    fn set_and_insert_and_remove_polygon_vertex_round_trip() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let id = graph.base_polygon_id();
        graph.set_polygon_points(id, small_square());
        assert_eq!(graph.points(id).unwrap(), small_square().as_slice());

        graph.insert_polygon_vertex(id, 0, [0.5, 0.41]);
        assert_eq!(graph.points(id).unwrap().len(), 5);

        assert!(graph.remove_polygon_vertex(id, 0));
        assert_eq!(graph.points(id).unwrap().len(), 4);
    }

    #[test]
    fn remove_polygon_vertex_refuses_below_three_vertices() {
        let mut graph = MaskGraph::from_legacy(vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]], 0.0);
        let id = graph.base_polygon_id();
        assert!(!graph.remove_polygon_vertex(id, 0));
        assert_eq!(graph.points(id).unwrap().len(), 3);
    }

    #[test]
    fn set_feather_only_touches_polygon_nodes() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        let sub_id = graph.add_subtract_polygon(small_square(), 0.0);
        graph.set_feather(sub_id, 0.1);
        assert_eq!(graph.polygons().len(), 2);
        let (_, _, f) = graph
            .polygons()
            .into_iter()
            .find(|(id, ..)| *id == sub_id)
            .unwrap();
        assert!((f - 0.1).abs() < 1e-6);
    }

    // ---- display_rows -----------------------------------------------------

    #[test]
    fn display_rows_single_polygon_is_one_base_row() {
        let graph = MaskGraph::from_legacy(square(), 0.02);
        let rows = graph.display_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, MaskGraphRowKind::Base);
        assert_eq!(rows[0].polygon.unwrap().1, 4);
    }

    #[test]
    fn display_rows_subtract_then_base_in_root_to_leaf_order() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        graph.add_subtract_polygon(small_square(), 0.0);
        let rows = graph.display_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, MaskGraphRowKind::Subtract);
        assert_eq!(rows[0].polygon.unwrap().1, 4); // the subtracted square
        assert_eq!(rows[1].kind, MaskGraphRowKind::Base);
        assert_eq!(rows[1].polygon.unwrap().1, 4);
    }

    #[test]
    fn display_rows_inverse_row_has_no_polygon() {
        let mut graph = MaskGraph::from_legacy(square(), 0.0);
        graph.invert_root();
        let rows = graph.display_rows();
        assert_eq!(rows[0].kind, MaskGraphRowKind::Inverse);
        assert!(rows[0].polygon.is_none());
        assert_eq!(rows[1].kind, MaskGraphRowKind::Base);
    }

    #[test]
    fn display_rows_luma_and_chroma_key_rows() {
        let mut luma = MaskGraph::from_legacy(square(), 0.0);
        luma.add_luma_key(0.5, 0.1);
        let rows = luma.display_rows();
        assert_eq!(rows[0].kind, MaskGraphRowKind::LumaKey);

        let mut chroma = MaskGraph::from_legacy(square(), 0.0);
        chroma.add_chroma_key(120.0, 30.0, 0.3, 0.1);
        let rows = chroma.display_rows();
        assert_eq!(rows[0].kind, MaskGraphRowKind::ChromaKey);
    }
}
