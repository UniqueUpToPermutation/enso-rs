//! The scene as ECS components: what the sim sets, a `RenderDelta`
//! carries (only what changed) and the render ECS reads back through the
//! renderer's queries. No GPU needed.

use okami_ecs::{Ecs, World, WorldTransform};
use okami_visual::{
    GlobalsQuery, InstanceValues, MaterialValues, MeshQuery, Param, Pose, RenderDelta, RenderSceneGlobals, TextString,
    Transform,
    okami_asset::{ContentPort, Material, Mesh, Registry, Resource, Shader, ShaderData, ShaderKind, mesh::MeshData},
    glam::{Vec3, Vec4},
    static_mesh::MeshDraw,
};

/// A cube and a material, made in code (no backends: nothing is drawn here).
fn assets(registry: &Registry) -> (Resource<Mesh>, Resource<Material>) {
    let shader = registry.insert(
        &ContentPort::made_in_code(|_| {}),
        "gen:shader",
        Shader { kind: ShaderKind::Mesh },
        ShaderData { source: String::new() },
    );
    let mesh = Mesh::insert(registry, &ContentPort::made_in_code(|_| {}), "gen:cube", MeshData::cube(1.0));
    let material = Material::new(shader).insert(registry, &ContentPort::made_in_code(|_| {}), "gen:material");
    (mesh, material)
}

fn draw() -> MeshDraw {
    let (mesh, material) = assets(&Registry::new());
    MeshDraw::new(mesh, material)
}

/// The queries the passes read, refreshed by hand.
#[derive(Default)]
struct Queries {
    globals: GlobalsQuery,
    meshes: MeshQuery,
}

/// A sim world and the render ECS it sends its changes to.
struct Pair {
    sim: World,
    render: Ecs,
    delta: RenderDelta,
    queries: Queries,
}

impl Pair {
    fn new() -> Self {
        Self { sim: World::new(), render: Ecs::new(), delta: RenderDelta::new(), queries: Queries::default() }
    }

    /// Send what changed; returns how many changes the delta carried.
    fn send(&mut self) -> usize {
        self.sim.collect(&mut self.delta);
        let changes = self.delta.changes::<WorldTransform>().unwrap().len()
            + self.delta.changes::<MeshDraw>().unwrap().len()
            + self.delta.changes::<InstanceValues>().unwrap().len()
            + self.delta.changes::<RenderSceneGlobals>().unwrap().len()
            + self.delta.changes::<MaterialValues>().unwrap().len()
            + self.delta.changes::<Pose>().unwrap().len()
            + self.delta.changes::<TextString>().unwrap().len()
            + self.delta.despawned().len();
        self.render.world_mut().apply_delta(&mut self.delta);
        self.queries.globals.refresh_from(&self.render);
        self.queries.meshes.refresh_from(&self.render);
        changes
    }
}

fn at(position: Vec3) -> WorldTransform {
    WorldTransform(Transform::from_translation(position).to_matrix())
}

#[test]
fn objects_keep_what_earlier_deltas_set() {
    let mut pair = Pair::new();
    let root = pair.sim.spawn();
    pair.sim.insert(root, RenderSceneGlobals { clear_color: Vec4::new(0.5, 0.0, 0.0, 1.0), ..Default::default() });
    let cube = pair.sim.spawn();
    pair.sim.insert(cube, draw().with_color(Vec4::X));
    // The renderer draws by world transforms (a sim's PropagateTransforms makes them).
    pair.sim.insert(cube, at(Vec3::Y));
    assert_eq!(pair.send(), 3, "the first delta: everything");

    // Only the transform and the time change; the colour and clear colour stay.
    pair.sim.insert(cube, at(Vec3::Z));
    pair.sim.get_mut::<RenderSceneGlobals>(root).unwrap().time = 1.0;
    assert_eq!(pair.send(), 2);
    assert_eq!(pair.send(), 0, "nothing changed");

    let view = pair.queries.meshes.view();
    let (_, (mesh, transform, _)) = view.iter().next().unwrap();
    assert_eq!(mesh.color, Vec4::X);
    assert_eq!(transform.unwrap().matrix().w_axis.truncate(), Vec3::Z);
    drop(view);
    let view = pair.queries.globals.view();
    let (_, (globals, _)) = view.iter().next().unwrap();
    assert_eq!((globals.clear_color.x, globals.time), (0.5, 1.0));
}

#[test]
fn removing_a_part_keeps_the_object_and_despawning_removes_it() {
    let mut pair = Pair::new();
    let thing = pair.sim.spawn();
    pair.sim.insert(thing, draw());
    pair.sim.insert(thing, Pose::new(vec![Transform::IDENTITY; 3]));
    pair.sim.insert(thing, TextString::new("hello"));
    pair.send();
    assert_eq!(pair.queries.meshes.len(), 1);

    pair.sim.remove::<MeshDraw>(thing);
    pair.sim.get_mut::<Pose>(thing).unwrap().joints_mut().truncate(2);
    pair.send();
    assert_eq!(pair.queries.meshes.len(), 0);
    {
        let world = pair.render.world();
        let here = thing; // the same id in every world
        assert_eq!(world.get::<Pose>(here).unwrap().joints().len(), 2);
        assert_eq!(world.get::<TextString>(here).unwrap().as_str(), "hello");
    }

    pair.sim.despawn(thing);
    assert_eq!(pair.send(), 1);
    assert!(pair.render.world().is_empty());
}

#[test]
fn instance_values_merge_by_name_and_material_values_persist() {
    let (velocity, age) = (Param::<f32>::new("velocity"), Param::<f32>::new("age"));
    let glow = Param::<Vec3>::new("glow");
    let registry = Registry::new();
    let (_, material) = assets(&registry);

    let mut values = InstanceValues::new().with(velocity, 1.0).with(age, 2.0);
    values.set(velocity, 3.0); // replaced, not added
    assert_eq!(values.len(), 2);
    values.clear();
    assert!(values.is_empty());

    let mut pair = Pair::new();
    let root = pair.sim.spawn();
    pair.sim.insert(root, RenderSceneGlobals::default());
    let mut materials = MaterialValues::new();
    materials.set(&material, glow, Vec3::ONE);
    pair.sim.insert(root, materials);
    pair.send();
    pair.send(); // nothing changed: the value stays
    let view = pair.queries.globals.view();
    let (_, (_, materials)) = view.iter().next().unwrap();
    assert_eq!(materials.unwrap().len(), 1);
    drop(view);

    pair.sim.get_mut::<MaterialValues>(root).unwrap().reset(&material, glow);
    pair.send();
    let view = pair.queries.globals.view();
    assert!(view.iter().next().unwrap().1.1.unwrap().is_empty());
}
