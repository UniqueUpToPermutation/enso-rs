//! [`build`]: compile a content folder, rebuilding only what changed.

use std::{path::Path, sync::Arc};

use enso_block::{Block, BlockId, InterfaceId, Key, LinkError, Linker, Ports, Registrar, Workstream};

use crate::{
    ContentError, Importers, Outcome,
    importer::AnyImporter,
    manifest::Manifest,
    plan::{NodeKind, Plan, plan},
};

/// How to build.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    /// Rebuild everything, whatever the manifest says.
    pub force: bool,
}

/// What a build did. Paths are as named in the content folder.
#[derive(Debug, Default, PartialEq)]
pub struct BuildReport {
    pub compiled: Vec<String>,
    /// (file, why)
    pub failed: Vec<(String, String)>,
    /// Files that were already built from what's there now.
    pub up_to_date: usize,
    /// Sources gone since the last build, whose outputs were deleted.
    pub removed: Vec<String>,
    /// Problems that don't stop the build (unused TOML files).
    pub warnings: Vec<String>,
}

/// Compile everything in `content` that changed since the last build into
/// `out` (see the [crate docs](crate)). A file that fails is reported and
/// tried again next time; the others are built regardless.
pub fn build(
    content: &Path,
    out: &Path,
    importers: &Importers,
    options: BuildOptions,
) -> Result<BuildReport, ContentError> {
    let plan = plan(content, out, importers)?;
    let old = if options.force { Manifest::default() } else { Manifest::load(out) };
    let mut report = BuildReport { warnings: plan.warnings.clone(), ..Default::default() };

    // Dirty: changed since the last build, or downstream of something that
    // did. Upstream nodes come first, so one pass sees every ancestor.
    let mut dirty = vec![false; plan.nodes.len()];
    for (i, node) in plan.nodes.iter().enumerate() {
        let changed = old.checksums.get(&node.key) != Some(&node.checksum)
            || matches!(&node.kind, NodeKind::Compile { output, .. } if !output.is_file());
        dirty[i] = changed || node.upstream.is_some_and(|up| dirty[up]);
    }
    // Keep the dirty compile blocks and everything upstream of them: their
    // parameters come from there, even where nothing changed.
    let mut keep = vec![false; plan.nodes.len()];
    for (i, node) in plan.nodes.iter().enumerate().rev() {
        let compile = matches!(node.kind, NodeKind::Compile { .. });
        if (compile && dirty[i]) || keep[i] {
            keep[i] = true;
            if let Some(up) = node.upstream {
                keep[up] = true;
            }
        }
    }

    let outcomes = if keep.iter().any(|&k| k) { run(&plan, &keep)? } else { Vec::new() };

    let mut manifest = Manifest::default();
    for (i, node) in plan.nodes.iter().enumerate() {
        let NodeKind::Compile { output, .. } = &node.kind else {
            manifest.checksums.insert(node.key.clone(), node.checksum.clone());
            continue;
        };
        let output = output.strip_prefix(out).unwrap_or(output).to_string_lossy().replace('\\', "/");
        if !dirty[i] {
            report.up_to_date += 1;
        } else {
            match outcomes.iter().find(|(n, _)| *n == i).map(|(_, o)| o) {
                Some(Outcome::Compiled { .. }) => report.compiled.push(node.key.clone()),
                Some(Outcome::Failed(why)) => {
                    report.failed.push((node.key.clone(), why.clone()));
                    continue; // no entry: tried again next time
                }
                _ => {
                    report.failed.push((node.key.clone(), "the importer crashed (see the log)".into()));
                    continue;
                }
            }
        }
        manifest.checksums.insert(node.key.clone(), node.checksum.clone());
        manifest.outputs.insert(node.key.clone(), output);
    }

    // Sources that are gone: delete what was built from them.
    for (source, output) in &old.outputs {
        if !manifest.outputs.contains_key(source) && !plan.nodes.iter().any(|n| &n.key == source) {
            let path = out.join(output);
            match std::fs::remove_file(&path) {
                Ok(()) => report.removed.push(source.clone()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => report.removed.push(source.clone()),
                Err(source) => return Err(ContentError::Io { path, source }),
            }
        }
    }
    std::fs::create_dir_all(out).map_err(ContentError::io(out))?;
    manifest.save(out)?;
    Ok(report)
}

/// Build the kept part of the plan as a workstream, step it once (every
/// block after the ones it takes parameters from), and read each compile
/// block's outcome.
fn run(plan: &Plan, keep: &[bool]) -> Result<Vec<(usize, Outcome)>, ContentError> {
    let root = BlockId::random();
    let id = |node: usize| root.child(Key::named(&plan.nodes[node].key));
    let graph = ContentBuild {
        nodes: plan
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| keep[*i])
            .map(|(i, node)| PlannedBlock {
                id: id(i),
                label: node.key.clone(),
                importer: plan.importers[node.importer].clone(),
                kind: match &node.kind {
                    NodeKind::Defaults => NodeKind::Defaults,
                    NodeKind::Override { text } => NodeKind::Override { text: text.clone() },
                    NodeKind::Compile { source, output } => {
                        NodeKind::Compile { source: source.clone(), output: output.clone() }
                    }
                },
                upstream: node.upstream.map(id),
            })
            .collect(),
    };
    let options = enso_block::BuildOptions { id: Some(root), ..Default::default() };
    let mut workstream = Workstream::build_with(graph, options)
        .map_err(|err| ContentError::Invalid(format!("couldn't build the content graph: {err}")))?;
    workstream.step();

    let outcomes = plan
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, node)| keep[*i] && matches!(node.kind, NodeKind::Compile { .. }))
        .map(|(i, _)| {
            let port = InterfaceId { block: id(i), key: Key::named("outcome") };
            let outcome = workstream.read_id::<Outcome>(port).map(|o| o.clone()).unwrap_or_default();
            (i, outcome)
        })
        .collect();
    Ok(outcomes)
}

/// One block of the build graph, to be created by its importer.
struct PlannedBlock {
    id: BlockId,
    label: String,
    importer: Arc<dyn AnyImporter>,
    kind: NodeKind,
    upstream: Option<BlockId>,
}

/// The build graph's root: a data-defined composite (like the audio
/// patch) with a child per planned block, linked parameters-out →
/// parameters-in.
#[derive(Ports)]
struct ContentBuild {
    nodes: Vec<PlannedBlock>,
}

impl Block for ContentBuild {
    fn register(&mut self, r: &mut Registrar) {
        for node in &self.nodes {
            let (id, label) = (node.id, node.label.clone());
            match &node.kind {
                NodeKind::Defaults => node.importer.add_defaults(r, id, label),
                NodeKind::Override { text } => {
                    node.importer.add_override(r, id, label.clone(), label, text.clone());
                }
                NodeKind::Compile { source, output } => {
                    node.importer.add_compile(r, id, label, source.clone(), output.clone());
                }
            }
        }
    }

    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        for node in &self.nodes {
            if let Some(upstream) = node.upstream {
                let from = InterfaceId { block: upstream, key: Key::named("params") };
                l.connect_ids(from, InterfaceId { block: node.id, key: Key::named("input") })?;
            }
        }
        Ok(())
    }
}
