//! Navigation: places joined to each other ([`NavGraph`]), a component on
//! an entity, and the shortest way between two of them (A*). Behaviours ask
//! it with the `find_path` node; Rust, with [`NavGraph::find_path`].

use std::{
    cmp::{Ordering, Reverse},
    collections::BinaryHeap,
};

use glam::{Mat4, Vec3};
use okami_ecs::Component;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Places (nodes) and which are joined (edges), in the space of the entity
/// it's on: they move, turn and scale with it.
///
/// In a scene file:
///
/// ```toml
/// [entity.NavGraph]
/// nodes = [[0, 0, 0], [2, 0, 0], [2, 0, 3]]
/// edges = [[0, 1], [1, 2, 5.0]]   # two nodes, by their place in the list from 0;
///                                 # then what going along it costs (default: its length)
/// ```
///
/// An edge goes both ways. Built in Rust with [`NavGraph::new`], which
/// checks it, as reading one does.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Written", into = "Written")]
pub struct NavGraph {
    nodes: Vec<Vec3>,
    edges: Vec<NavEdge>,
    /// Each node's neighbours and what going there costs.
    next: Vec<Vec<(u32, f32)>>,
    /// The least any edge costs for each unit it crosses: how little a
    /// distance still to go can cost.
    least: f32,
}

impl Component for NavGraph {}

/// Two nodes joined, both ways.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavEdge {
    pub a: u32,
    pub b: u32,
    /// What going along it costs; `None`: its length.
    pub cost: Option<f32>,
}

/// A way through a [`NavGraph`].
#[derive(Debug, Clone, PartialEq)]
pub struct NavPath {
    /// The nodes it goes by, in order, the first and the last included
    /// (their place in [`NavGraph::nodes`]).
    pub nodes: Vec<usize>,
    /// What its edges cost together: 0 if it starts where it ends.
    pub cost: f32,
}

impl NavGraph {
    /// Nodes and the edges joining them. An error says which is wrong: a
    /// node that's no place, an edge to a node there isn't, a cost below 0.
    pub fn new(nodes: Vec<Vec3>, edges: Vec<NavEdge>) -> Result<Self, String> {
        if let Some(i) = nodes.iter().position(|n| !n.is_finite()) {
            return Err(format!("node {i} isn't a place: {}", nodes[i]));
        }
        let mut next = vec![Vec::new(); nodes.len()];
        let mut least = f32::INFINITY;
        for (i, &NavEdge { a, b, cost }) in edges.iter().enumerate() {
            let (Some(from), Some(to)) = (nodes.get(a as usize), nodes.get(b as usize)) else {
                return Err(format!("edge {i} joins nodes {a} and {b}: there are {} (the first is 0)", nodes.len()));
            };
            let length = from.distance(*to);
            let cost = cost.unwrap_or(length);
            if !(cost.is_finite() && cost >= 0.0) {
                return Err(format!("edge {i} costs {cost}: it must be 0 or more"));
            }
            if length > 0.0 {
                least = least.min(cost / length);
            }
            next[a as usize].push((b, cost));
            next[b as usize].push((a, cost));
        }
        Ok(Self { nodes, edges, next, least: if least.is_finite() { least } else { 0.0 } })
    }

    /// Where its nodes are, in its entity's space.
    pub fn nodes(&self) -> &[Vec3] {
        &self.nodes
    }

    pub fn edges(&self) -> &[NavEdge] {
        &self.edges
    }

    /// The node nearest `point`, a place in the world, with the graph's
    /// entity at `placed` (the first, if several are as near). `None` if it
    /// has no nodes. Looks at every node.
    pub fn nearest(&self, placed: Mat4, point: Vec3) -> Option<usize> {
        let away = |node: &Vec3| placed.transform_point3(*node).distance_squared(point);
        let all = self.nodes.iter().map(away).enumerate().filter(|(_, d)| d.is_finite());
        all.min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(i, _)| i)
    }

    /// The cheapest way from the node nearest `from` to the one nearest
    /// `to` (places in the world, the graph's entity at `placed`). `None`
    /// if nothing joins them.
    pub fn find_path(&self, placed: Mat4, from: Vec3, to: Vec3) -> Option<NavPath> {
        self.path_between(self.nearest(placed, from)?, self.nearest(placed, to)?)
    }

    /// The cheapest way from node `start` to node `end`: A*.
    ///
    /// Nodes are looked at in order of what reaching them cost plus the
    /// least that could still be ahead: the straight distance to the end,
    /// at the graph's cheapest cost for each unit. That never says too
    /// much, so the first way to reach the end is the cheapest.
    pub fn path_between(&self, start: usize, end: usize) -> Option<NavPath> {
        let goal = *self.nodes.get(end)?;
        self.nodes.get(start)?;
        // A hair less, so rounding never makes it too much.
        let ahead = |node: usize| self.nodes[node].distance(goal) * self.least * 0.9999;
        // For each node, the cheapest found so far and from where.
        let mut reached: Vec<(f32, usize)> = vec![(f32::INFINITY, usize::MAX); self.nodes.len()];
        reached[start].0 = 0.0;
        let mut open = BinaryHeap::from([Reverse(Open { total: ahead(start), cost: 0.0, node: start })]);
        while let Some(Reverse(Open { cost, node, .. })) = open.pop() {
            if node == end {
                let mut nodes = vec![end];
                let mut at = end;
                while at != start {
                    at = reached[at].1;
                    nodes.push(at);
                }
                nodes.reverse();
                return Some(NavPath { nodes, cost });
            }
            if cost > reached[node].0 {
                continue; // a cheaper way here was found since
            }
            for &(to, step) in &self.next[node] {
                let (to, cost) = (to as usize, cost + step);
                if cost < reached[to].0 {
                    reached[to] = (cost, node);
                    open.push(Reverse(Open { total: cost + ahead(to), cost, node: to }));
                }
            }
        }
        None
    }
}

/// A node to look at: ordered by its least possible total, then (so the
/// answer is always the same) the furthest along, then its place.
struct Open {
    total: f32,
    cost: f32,
    node: usize,
}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        self.total.total_cmp(&other.total).then(other.cost.total_cmp(&self.cost)).then(self.node.cmp(&other.node))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

/// A [`NavGraph`] as a scene file writes it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
#[derive(Default)]
struct Written {
    nodes: Vec<Vec3>,
    edges: Vec<NavEdge>,
}

impl TryFrom<Written> for NavGraph {
    type Error = String;

    fn try_from(written: Written) -> Result<Self, String> {
        Self::new(written.nodes, written.edges)
    }
}

impl From<NavGraph> for Written {
    fn from(graph: NavGraph) -> Self {
        Self { nodes: graph.nodes, edges: graph.edges }
    }
}

/// `[a, b]`, or `[a, b, cost]`.
impl Serialize for NavEdge {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.cost {
            Some(cost) => (self.a, self.b, cost).serialize(serializer),
            None => (self.a, self.b).serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for NavEdge {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Edge;
        impl<'de> de::Visitor<'de> for Edge {
            type Value = NavEdge;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an edge: [node, node] or [node, node, cost]")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<NavEdge, A::Error> {
                let a = seq.next_element()?.ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let b = seq.next_element()?.ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let cost = seq.next_element()?;
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(4, &self));
                }
                Ok(NavEdge { a, b, cost })
            }
        }
        deserializer.deserialize_seq(Edge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(a: u32, b: u32) -> NavEdge {
        NavEdge { a, b, cost: None }
    }

    /// A square with a long way round: 0 ─ 1 ─ 2 along two sides, 0 ─ 3 ─ 2
    /// by a far corner; 4 alone.
    fn square() -> NavGraph {
        let nodes = vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 9.0), Vec3::splat(50.0)];
        NavGraph::new(nodes, vec![edge(0, 1), edge(1, 2), edge(0, 3), edge(3, 2)]).unwrap()
    }

    #[test]
    fn the_shortest_way_between_the_nearest_nodes() {
        let graph = square();
        let way = graph.find_path(Mat4::IDENTITY, Vec3::new(-0.3, 0.2, 0.0), Vec3::new(1.2, 0.0, 1.1)).unwrap();
        assert_eq!(way, NavPath { nodes: vec![0, 1, 2], cost: 2.0 });
        // Both ways.
        assert_eq!(graph.path_between(2, 0).unwrap().nodes, [2, 1, 0]);
        // Already there: that node alone, for nothing.
        assert_eq!(graph.path_between(1, 1), Some(NavPath { nodes: vec![1], cost: 0.0 }));
        assert_eq!(graph.path_between(0, 4), None, "nothing joins them");
        assert_eq!(graph.path_between(0, 5), None, "no such node");
        assert_eq!(graph.find_path(Mat4::IDENTITY, Vec3::NAN, Vec3::ZERO), None);
        assert_eq!(NavGraph::default().find_path(Mat4::IDENTITY, Vec3::ZERO, Vec3::ZERO), None);
    }

    #[test]
    fn it_moves_with_its_entity() {
        let placed = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)) * Mat4::from_scale(Vec3::splat(2.0));
        assert_eq!(square().nearest(placed, Vec3::new(11.9, 0.0, 0.1)), Some(1));
    }

    #[test]
    fn an_edge_can_cost_other_than_its_length() {
        let nodes = || vec![Vec3::ZERO, Vec3::X, Vec3::X * 2.0, Vec3::Y * 9.0];
        let cost = |a, b, cost| NavEdge { a, b, cost: Some(cost) };
        // The long way round is cheaper than the short one.
        let graph = NavGraph::new(nodes(), vec![cost(0, 1, 5.0), cost(1, 2, 5.0), cost(0, 3, 1.0), cost(3, 2, 1.0)]).unwrap();
        assert_eq!(graph.path_between(0, 2), Some(NavPath { nodes: vec![0, 3, 2], cost: 2.0 }));
        // Free edges too.
        let graph = NavGraph::new(nodes(), vec![edge(0, 2), cost(0, 3, 0.0), cost(3, 2, 0.0)]).unwrap();
        assert_eq!(graph.path_between(0, 2).unwrap().nodes, [0, 3, 2]);
    }

    /// Against trying every way (Bellman-Ford), on scattered graphs with
    /// costs both above and below their edges' lengths.
    #[test]
    fn as_cheap_as_any_way_there_is() {
        let mut seed = 1u32;
        let mut random = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for _ in 0..40 {
            let nodes: Vec<Vec3> = (0..25).map(|_| Vec3::new(random(), random(), random()) * 10.0).collect();
            let edges: Vec<NavEdge> = (0..45)
                .map(|_| {
                    let (a, b) = ((random() * 25.0) as u32, (random() * 25.0) as u32);
                    NavEdge { a, b, cost: (random() < 0.5).then(|| random() * 20.0) }
                })
                .collect();
            let graph = NavGraph::new(nodes.clone(), edges.clone()).unwrap();
            let mut best = [f32::INFINITY; 25];
            best[0] = 0.0;
            for _ in 0..25 {
                for e in &edges {
                    let (a, b) = (e.a as usize, e.b as usize);
                    let cost = e.cost.unwrap_or(nodes[a].distance(nodes[b]));
                    best[a] = best[a].min(best[b] + cost);
                    best[b] = best[b].min(best[a] + cost);
                }
            }
            for (end, &best) in best.iter().enumerate() {
                match graph.path_between(0, end) {
                    Some(way) => {
                        assert!((way.cost - best).abs() < 1e-3, "{} against {best}", way.cost);
                        assert!(way.nodes.windows(2).all(|w| graph.next[w[0]].iter().any(|n| n.0 as usize == w[1])));
                    }
                    None => assert!(best.is_infinite()),
                }
            }
        }
    }

    #[test]
    fn scene_files_write_one_and_mistakes_are_said() {
        let text = "nodes = [[0, 0, 0], [2, 0, 0], [2, 0, 3]]\nedges = [[0, 1], [1, 2, 5]]";
        let graph: NavGraph = toml::from_str(text).unwrap();
        assert_eq!(graph.path_between(0, 2).unwrap().cost, 7.0);
        let again: NavGraph = toml::Value::try_from(graph.clone()).unwrap().try_into().unwrap();
        assert_eq!(again, graph);
        let err = |text: &str| toml::from_str::<NavGraph>(text).unwrap_err().to_string();
        assert!(err("nodes = [[0, 0, 0]]\nedges = [[0, 1]]").contains("edge 0 joins nodes 0 and 1: there are 1"));
        assert!(err("nodes = [[0, 0, 0]]\nedges = [[0, 0, -1]]").contains("0 or more"));
        assert!(err("edges = [[0]]").contains("[node, node, cost]"));
        assert!(err("nodes = [[0, 0, nan]]").contains("node 0 isn't a place"));
    }
}
