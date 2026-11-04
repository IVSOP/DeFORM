use std::f32::consts::{FRAC_PI_2, TAU};

use bevy::{
    asset::RenderAssetUsages, mesh::Indices, prelude::*,
    render::render_resource::PrimitiveTopology, window::PresentMode,
};
use bevy_egui::{EguiContexts, EguiPlugin, EguiPrimaryContextPass, egui};
use bevy_egui_notify::EguiToastsPlugin;
use deform_core::{
    DeformClient, DeformGameState, DeformUserLogic, Pubkey, accounts::lobby::LobbyState,
};
use kart::{
    logic::*,
    network::{KartQuic, NoAuth},
};
use tokio_util::sync::CancellationToken;

const COLORS: [[u8; 3]; 8] = [
    [255, 103, 74],
    [75, 213, 239],
    [255, 203, 80],
    [178, 134, 255],
    [100, 225, 152],
    [255, 131, 196],
    [114, 151, 255],
    [235, 237, 241],
];
const NAMES: [&str; 8] = [
    "COMET", "RIPTIDE", "SUNBURST", "ORBIT", "CLOVER", "BUBBLE", "VOLT", "GHOST",
];

#[derive(Resource)]
pub(crate) struct Session {
    pub(crate) client: Option<DeformClient<KartGame>>,
    pub(crate) player: Pubkey,
    pub(crate) racers: usize,
    pub(crate) online: bool,
    pub(crate) autopilot: bool,
    pub(crate) menu_open: bool,
    pending_use_item: Option<u16>,
    offline_on_launch: bool,
    overhead: bool,
    ping: f64,
    settled: bool,
    pub(crate) error: Option<String>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(client) = &self.client {
            client.shutdown();
        }
    }
}

#[derive(Resource)]
pub(crate) struct Snapshot(pub(crate) RaceState);
#[derive(Component)]
struct Racer(Pubkey);
#[derive(Component)]
struct Pickup;
#[derive(Component)]
struct HazardVisual;
#[derive(Component)]
struct MissileVisual;
#[derive(Resource)]
struct SceneAssets {
    cube: Handle<Mesh>,
    sphere: Handle<Mesh>,
    cone: Handle<Mesh>,
    white: Handle<StandardMaterial>,
    dark: Handle<StandardMaterial>,
    hazard: Handle<StandardMaterial>,
    missile: Handle<StandardMaterial>,
}

pub fn run_game(
    wallet: Option<std::path::PathBuf>,
    offline: bool,
    racers: usize,
    autopilot: bool,
) -> anyhow::Result<()> {
    let initial = lobby(racers);
    let LobbyState::NotStarted(waiting) = &initial.state else {
        unreachable!()
    };
    let state = KartGame::new_game_from_lobby(&initial.metadata, waiting)?;
    App::new()
        .insert_resource(Session {
            client: None,
            player: player_key(0),
            racers,
            online: false,
            autopilot,
            menu_open: !offline,
            pending_use_item: None,
            offline_on_launch: offline,
            overhead: false,
            ping: 0.0,
            settled: false,
            error: None,
        })
        .insert_resource(crate::menu::MenuState::new(wallet))
        .insert_resource(Snapshot(state))
        .insert_resource(ClearColor(Color::srgb_u8(142, 204, 224)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "DEFORM KART / Coral Circuit".into(),
                resolution: (1440, 900).into(),
                present_mode: PresentMode::AutoVsync,
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .add_plugins(EguiToastsPlugin::default())
        .add_systems(Startup, (setup, connect).chain())
        .add_systems(
            Update,
            (read_backend, sync_racers, sync_pickups, controls, animate).chain(),
        )
        .add_systems(EguiPrimaryContextPass, (crate::menu::draw, hud).chain())
        .run();
    Ok(())
}

pub(crate) fn start_offline(session: &mut Session, snapshot: &mut Snapshot) -> anyhow::Result<()> {
    let initial = lobby(session.racers);
    let LobbyState::NotStarted(waiting) = &initial.state else {
        unreachable!()
    };
    let state = KartGame::new_game_from_lobby(&initial.metadata, waiting)?;
    let player = player_key(0);
    let client = deform_offline::new_offline_client(
        player,
        initial,
        kart_bot,
        8_333,
        CancellationToken::new(),
    )?;
    if let Some(previous) = session.client.take() {
        previous.shutdown();
    }
    session.client = Some(client);
    session.player = player;
    session.online = false;
    session.menu_open = false;
    session.pending_use_item = None;
    session.settled = false;
    session.error = None;
    snapshot.0 = state;
    Ok(())
}

pub(crate) fn start_online(
    session: &mut Session,
    snapshot: &mut Snapshot,
    lobby: deform_core::accounts::lobby::Lobby<KartGame>,
    player: Pubkey,
    server: &str,
    skip_cert_verify: bool,
    fake_network: Option<deform_quic::netem::FakeNetwork>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !server.is_empty(),
        "Set the kart server address (or KART_SERVER_ADDR/server.addr for Remote)"
    );
    let state = match &lobby.state {
        LobbyState::NotStarted(waiting) => {
            anyhow::ensure!(
                waiting.player_status.contains_key(&player),
                "Join this lobby with the loaded wallet first"
            );
            KartGame::new_game_from_lobby(&lobby.metadata, waiting)?
        }
        LobbyState::Ongoing(ongoing) => ongoing.tick_info.game_state.clone(),
        LobbyState::Finished(_) => anyhow::bail!("This race has finished; create a new lobby"),
    };
    anyhow::ensure!(
        state.karts.contains_key(&player),
        "This wallet is not in the race"
    );
    let client = deform_quic::new_quic_client::<KartQuic>(
        server.into(),
        "localhost".into(),
        lobby,
        player,
        skip_cert_verify,
        8_333,
        NoAuth,
        CancellationToken::new(),
        fake_network,
    )?;
    if let Some(previous) = session.client.take() {
        previous.shutdown();
    }
    session.client = Some(client);
    session.player = player;
    session.racers = state.karts.len();
    session.online = true;
    session.menu_open = false;
    session.pending_use_item = None;
    session.settled = false;
    session.error = None;
    snapshot.0 = state;
    Ok(())
}

fn connect(mut session: ResMut<Session>, mut snapshot: ResMut<Snapshot>) {
    if session.offline_on_launch {
        if let Err(error) = start_offline(&mut session, &mut snapshot) {
            session.error = Some(error.to_string());
        }
    }
}

fn material(materials: &mut Assets<StandardMaterial>, rgb: [u8; 3]) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: Color::srgb_u8(rgb[0], rgb[1], rgb[2]),
        perceptual_roughness: 0.82,
        ..default()
    })
}

fn block(
    commands: &mut Commands,
    cube: &Handle<Mesh>,
    mat: &Handle<StandardMaterial>,
    pos: Vec3,
    scale: Vec3,
    yaw: f32,
) {
    commands.spawn((
        Mesh3d(cube.clone()),
        MeshMaterial3d(mat.clone()),
        Transform::from_translation(pos)
            .with_scale(scale)
            .with_rotation(Quat::from_rotation_y(yaw)),
    ));
}

const TRACK_SEGMENTS: usize = 256;

fn track_edge(index: usize, lateral: f32) -> Vec2 {
    // Wrap the final section to the identical first sample, including its normal.
    let angle = (index % TRACK_SEGMENTS) as f32 / TRACK_SEGMENTS as f32 * TAU;
    let tangent = track_tangent(angle);
    track_point(angle) + Vec2::new(-tangent.y, tangent.x) * lateral
}

fn road_mesh() -> Mesh {
    let mut positions = Vec::with_capacity(514);
    let mut indices = Vec::with_capacity(1536);
    for index in 0..=TRACK_SEGMENTS {
        for side in [1.0, -1.0] {
            let point = track_edge(index, ROAD_HALF_WIDTH * side);
            positions.push([point.x, 0.075, point.y]);
        }
        if index < TRACK_SEGMENTS {
            let base = index as u32 * 2;
            indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(
        Mesh::ATTRIBUTE_NORMAL,
        vec![[0.0_f32, 1.0, 0.0]; positions.len()],
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_indices(Indices::U32(indices))
}

fn kerb_mesh(side: f32, coral: bool) -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut face = |corners: [Vec3; 4], outward: Vec3| {
        let normal = outward.normalize();
        let base = positions.len() as u32;
        let winding = (corners[1] - corners[0])
            .cross(corners[2] - corners[0])
            .dot(normal);
        positions.extend(corners.map(|point| point.to_array()));
        normals.extend([normal.to_array(); 4]);
        if winding > 0.0 {
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        } else {
            indices.extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
        }
    };
    let at = |point: Vec2, height: f32| Vec3::new(point.x, height, point.y);
    for index in 0..TRACK_SEGMENTS {
        if (index % 4 < 2) != coral {
            continue;
        }
        let inner_a = track_edge(index, side * ROAD_HALF_WIDTH);
        let inner_b = track_edge(index + 1, side * ROAD_HALF_WIDTH);
        let outer_a = track_edge(index, side * (ROAD_HALF_WIDTH + 0.7));
        let outer_b = track_edge(index + 1, side * (ROAD_HALF_WIDTH + 0.7));
        let outward = at((outer_a - inner_a + outer_b - inner_b).normalize(), 0.0);
        // Neighbouring stripes use exactly the same cross-section: no padded
        // blocks, overlapping top faces, end caps, or coincident internal faces.
        face(
            [
                at(inner_a, 0.225),
                at(outer_a, 0.225),
                at(outer_b, 0.225),
                at(inner_b, 0.225),
            ],
            Vec3::Y,
        );
        face(
            [
                at(inner_a, 0.075),
                at(inner_a, 0.225),
                at(inner_b, 0.225),
                at(inner_b, 0.075),
            ],
            -outward,
        );
        face(
            [
                at(outer_a, 0.0),
                at(outer_b, 0.0),
                at(outer_b, 0.225),
                at(outer_a, 0.225),
            ],
            outward,
        );
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_indices(Indices::U32(indices))
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let cube = meshes.add(Cuboid::default());
    let sphere = meshes.add(Sphere::new(1.0).mesh().uv(16, 12));
    let cone = meshes.add(Cone {
        radius: 1.0,
        height: 1.0,
    });
    let road = material(&mut materials, [53, 65, 85]);
    let grass = material(&mut materials, [91, 183, 139]);
    let sand = material(&mut materials, [241, 221, 172]);
    let coral = material(&mut materials, [255, 119, 102]);
    let white = material(&mut materials, [245, 241, 221]);
    let dark = material(&mut materials, [30, 42, 58]);
    let trunk = material(&mut materials, [153, 107, 84]);
    let leaf = material(&mut materials, [39, 134, 113]);
    let pickup = material(&mut materials, [109, 234, 239]);
    let hazard = material(&mut materials, [255, 209, 64]);
    let missile = material(&mut materials, [255, 85, 70]);
    block(
        &mut commands,
        &cube,
        &sand,
        Vec3::new(0.0, -0.9, 0.0),
        Vec3::new(230.0, 1.0, 230.0),
        0.0,
    );
    block(
        &mut commands,
        &cube,
        &grass,
        Vec3::new(0.0, -0.4, 0.0),
        Vec3::new(182.0, 0.8, 182.0),
        0.0,
    );
    commands.spawn((Mesh3d(meshes.add(road_mesh())), MeshMaterial3d(road)));
    for side in [-1.0, 1.0] {
        for red in [true, false] {
            commands.spawn((
                Mesh3d(meshes.add(kerb_mesh(side, red))),
                MeshMaterial3d(if red { coral.clone() } else { white.clone() }),
            ));
        }
    }
    for index in 0..TRACK_SEGMENTS {
        let angle = index as f32 / TRACK_SEGMENTS as f32 * TAU;
        let a = track_point(angle);
        let b = track_point(angle + TAU / TRACK_SEGMENTS as f32);
        let center = (a + b) * 0.5;
        let direction = (b - a).normalize();
        let yaw = -direction.y.atan2(direction.x) - FRAC_PI_2;
        if index % 8 == 0 {
            block(
                &mut commands,
                &cube,
                &white,
                Vec3::new(center.x, 0.09, center.y),
                Vec3::new(0.16, 0.02, 1.9),
                yaw,
            );
        }
    }
    // Checkered start line and a freestanding gantry.
    let start = track_point(0.0);
    for x in 0..16 {
        for z in 0..2 {
            block(
                &mut commands,
                &cube,
                if (x + z) % 2 == 0 { &white } else { &dark },
                Vec3::new(start.x - 7.5 + x as f32, 0.095, z as f32 - 0.5),
                Vec3::new(1.0, 0.02, 1.0),
                0.0,
            );
        }
    }
    for side in [-1.0, 1.0] {
        block(
            &mut commands,
            &cube,
            &coral,
            Vec3::new(start.x + side * 9.0, 3.7, 0.0),
            Vec3::new(0.8, 7.4, 0.8),
            0.0,
        );
    }
    block(
        &mut commands,
        &cube,
        &coral,
        Vec3::new(start.x, 7.0, 0.0),
        Vec3::new(19.0, 1.2, 1.0),
        0.0,
    );
    for index in 0..9 {
        block(
            &mut commands,
            &cube,
            if index % 2 == 0 { &white } else { &dark },
            Vec3::new(start.x - 8.0 + index as f32 * 2.0, 7.0, -0.55),
            Vec3::new(1.95, 0.8, 0.12),
            0.0,
        );
    }
    // Procedural scenery, shared meshes and no external assets.
    for index in 0..64 {
        let angle = index as f32 * 2.39996;
        let radius = if index % 2 == 0 {
            27.0 + (index % 7) as f32 * 1.8
        } else {
            track_radius(angle) + 17.0 + (index % 5) as f32 * 1.8
        };
        let p = Vec3::new(angle.cos() * radius, 0.0, angle.sin() * radius);
        block(
            &mut commands,
            &cube,
            &trunk,
            p + Vec3::Y * 1.8,
            Vec3::new(0.65, 3.6, 0.65),
            angle,
        );
        commands.spawn((
            Mesh3d(cone.clone()),
            MeshMaterial3d(leaf.clone()),
            Transform::from_translation(p + Vec3::Y * 4.4).with_scale(Vec3::new(3.2, 5.0, 3.2)),
        ));
        if index % 3 == 0 {
            commands.spawn((
                Mesh3d(sphere.clone()),
                MeshMaterial3d(coral.clone()),
                Transform::from_translation(p + Vec3::new(3.0, 0.65, 0.0))
                    .with_scale(Vec3::new(1.5, 0.85, 1.2)),
            ));
        }
    }
    for index in 0..ITEM_BOX_COUNT {
        for point in item_box_positions(index) {
            commands.spawn((
                Pickup,
                Mesh3d(cube.clone()),
                MeshMaterial3d(pickup.clone()),
                Transform::from_xyz(point.x, 1.4, point.y).with_scale(Vec3::splat(1.7)),
            ));
        }
    }
    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.0,
            ..default()
        },
        Transform::from_xyz(30.0, 50.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Camera3d::default(),
        AmbientLight {
            brightness: 350.0,
            ..default()
        },
        Transform::from_xyz(74.0, 7.0, -11.0).looking_at(Vec3::new(67.0, 0.0, 5.0), Vec3::Y),
    ));
    commands.insert_resource(SceneAssets {
        cube,
        sphere,
        cone,
        white,
        dark,
        hazard,
        missile,
    });
}

fn sync_racers(
    mut commands: Commands,
    snapshot: Res<Snapshot>,
    assets: Res<SceneAssets>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    current: Query<(Entity, &Racer)>,
) {
    let mut existing = std::collections::HashSet::new();
    for (entity, racer) in &current {
        if snapshot.0.karts.contains_key(&racer.0) {
            existing.insert(racer.0);
        } else {
            commands.entity(entity).despawn();
        }
    }
    let cube = assets.cube.clone();
    let sphere = assets.sphere.clone();
    let white = assets.white.clone();
    let dark = assets.dark.clone();
    for (key, kart) in &snapshot.0.karts {
        if existing.contains(key) {
            continue;
        }
        let paint = material(&mut materials, COLORS[kart.slot as usize]);
        commands
            .spawn((Racer(*key), Transform::default(), Visibility::default()))
            .with_children(|parent| {
                // Kart faces local -Z; the simulation heading stays renderer independent.
                parent.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(paint.clone()),
                    Transform::from_xyz(0.0, 0.6, 0.0).with_scale(Vec3::new(1.35, 0.5, 2.0)),
                ));
                parent.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(paint.clone()),
                    Transform::from_xyz(0.0, 0.5, -1.0).with_scale(Vec3::new(1.6, 0.25, 0.35)),
                ));
                parent.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(dark.clone()),
                    Transform::from_xyz(0.0, 0.95, 0.35).with_scale(Vec3::new(0.7, 0.7, 0.45)),
                ));
                parent.spawn((
                    Mesh3d(sphere.clone()),
                    MeshMaterial3d(white.clone()),
                    Transform::from_xyz(0.0, 1.45, 0.15).with_scale(Vec3::splat(0.43)),
                ));
                parent.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(dark.clone()),
                    Transform::from_xyz(0.0, 1.47, -0.22).with_scale(Vec3::new(0.6, 0.18, 0.18)),
                ));
                for x in [-0.8, 0.8] {
                    for z in [-0.67, 0.67] {
                        parent.spawn((
                            Mesh3d(cube.clone()),
                            MeshMaterial3d(dark.clone()),
                            Transform::from_xyz(x, 0.36, z).with_scale(Vec3::new(0.35, 0.62, 0.6)),
                        ));
                    }
                }
                parent.spawn((
                    Mesh3d(cube.clone()),
                    MeshMaterial3d(paint),
                    Transform::from_xyz(0.0, 1.1, 1.0).with_scale(Vec3::new(1.6, 0.15, 0.3)),
                ));
            });
    }
}

fn read_backend(mut session: ResMut<Session>, mut snapshot: ResMut<Snapshot>) {
    if session.menu_open {
        return;
    }
    // Release the backend mutex before updating Bevy resources or rendering.
    let Some(client) = &session.client else {
        return;
    };
    let read = client.read_state().map(|shared| {
        let state = match &shared.lobby.state {
            LobbyState::Ongoing(o) => Some(o.tick_info.game_state.clone()),
            LobbyState::Finished(f) => Some(f.0.tick_info.game_state.clone()),
            _ => None,
        };
        (
            state,
            matches!(shared.lobby.state, LobbyState::Finished(_)),
            shared.stats.ping_ms,
            shared
                .internal_error
                .as_ref()
                .err()
                .map(ToString::to_string),
        )
    });
    match read {
        Ok((state, settled, ping, error)) => {
            session.settled = settled;
            if let Some(state) = state {
                snapshot.0 = state;
            }
            session.ping = ping;
            if error.is_some() {
                session.error = error;
            }
        }
        Err(error) => session.error = Some(error.to_string()),
    }
}

fn controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut session: ResMut<Session>,
    mut snapshot: ResMut<Snapshot>,
    mut exit: MessageWriter<AppExit>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        if session.menu_open {
            exit.write(AppExit::Success);
        } else {
            if let Some(client) = session.client.take() {
                client.shutdown();
            }
            session.menu_open = true;
            session.error = None;
        }
        return;
    }
    if session.menu_open {
        return;
    }
    if keys.just_pressed(KeyCode::KeyC) {
        session.overhead = !session.overhead;
    }
    if keys.just_pressed(KeyCode::KeyB) {
        session.autopilot = !session.autopilot;
    }
    if keys.just_pressed(KeyCode::Enter) && !session.online && snapshot.0.has_ended() {
        if let Err(error) = start_offline(&mut session, &mut snapshot) {
            session.error = Some(error.to_string());
        }
        return;
    }
    if snapshot.0.has_ended() || session.error.is_some() {
        return;
    }
    let (item, cooldown) = snapshot
        .0
        .karts
        .get(&session.player)
        .map_or((0, 0), |kart| (kart.item, kart.pickup_cooldown));
    if item == 0
        || session
            .pending_use_item
            .is_some_and(|previous| cooldown > previous)
    {
        // A cooldown increase acknowledges a new pickup, even if spending the
        // previous item and refilling the slot happened in the same tick.
        session.pending_use_item = None;
    }
    if item != 0 && keys.just_pressed(KeyCode::KeyE) {
        // Latch the press until the published state acknowledges consumption.
        // A single render-frame pulse can be overwritten before an offline tick;
        // repeating a held key also used to spend items acquired later.
        session.pending_use_item = Some(cooldown);
    }
    let pressed = |a, b| keys.pressed(a) || keys.pressed(b);
    let input = if session.autopilot {
        kart_bot(&snapshot.0, &session.player, &KartInputs::default())
    } else {
        KartInputs {
            throttle: (pressed(KeyCode::KeyW, KeyCode::ArrowUp) as i8
                - pressed(KeyCode::KeyS, KeyCode::ArrowDown) as i8)
                * 100,
            steer: (pressed(KeyCode::KeyD, KeyCode::ArrowRight) as i8
                - pressed(KeyCode::KeyA, KeyCode::ArrowLeft) as i8)
                * 100,
            drift: keys.pressed(KeyCode::Space),
            use_item: session.pending_use_item.is_some(),
            reset: keys.pressed(KeyCode::KeyR),
        }
    };
    if let Some(client) = &session.client {
        if let Err(error) = client.set_inputs(input) {
            // Finish can arrive between this frame's read and input send.
            let finished = client
                .read_state()
                .is_ok_and(|shared| matches!(shared.lobby.state, LobbyState::Finished(_)));
            if !finished {
                session.error = Some(error.to_string());
            }
        }
    }
}

fn sync_pickups(
    session: Res<Session>,
    snapshot: Res<Snapshot>,
    mut pickups: Query<&mut Visibility, With<Pickup>>,
) {
    // Pickup cooldown is per racer. Hide boxes for this player while their slot
    // is full or cooling down; other clients retain their own availability.
    let available = session.menu_open
        || snapshot
            .0
            .karts
            .get(&session.player)
            .is_some_and(Kart::can_pick_up_item);
    for mut visibility in &mut pickups {
        *visibility = if available {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

fn animate(
    mut commands: Commands,
    time: Res<Time>,
    session: Res<Session>,
    snapshot: Res<Snapshot>,
    assets: Res<SceneAssets>,
    mut racers: Query<(&Racer, &mut Transform), (Without<Camera3d>, Without<Pickup>)>,
    mut camera: Query<&mut Transform, (With<Camera3d>, Without<Racer>, Without<Pickup>)>,
    mut pickups: Query<&mut Transform, (With<Pickup>, Without<Racer>, Without<Camera3d>)>,
    hazards: Query<Entity, With<HazardVisual>>,
    missiles: Query<Entity, With<MissileVisual>>,
) {
    for (racer, mut transform) in &mut racers {
        if let Some(kart) = snapshot.0.karts.get(&racer.0) {
            transform.translation = Vec3::new(kart.position.x, 0.1, kart.position.y);
            transform.rotation = Quat::from_rotation_y(-kart.heading - FRAC_PI_2)
                * Quat::from_rotation_z(if kart.drift_charge > 0 {
                    (time.elapsed_secs() * 22.0).sin() * 0.035
                } else {
                    0.0
                });
        }
    }
    if let Some(kart) = snapshot.0.karts.get(&session.player) {
        let pos = Vec3::new(kart.position.x, 0.0, kart.position.y);
        let forward = Vec3::new(kart.heading.cos(), 0.0, kart.heading.sin());
        let target = if session.overhead {
            pos + Vec3::new(0.0, 100.0, -25.0)
        } else {
            pos - forward * (10.0 + kart.speed() * 0.045) + Vec3::Y * 6.5
        };
        for mut camera in &mut camera {
            let blend = 1.0 - (-7.0 * time.delta_secs()).exp();
            camera.translation = camera.translation.lerp(target, blend);
            camera.look_at(pos + forward * 5.0 + Vec3::Y, Vec3::Y);
        }
    }
    for mut transform in &mut pickups {
        transform.rotation = Quat::from_euler(EulerRot::XYZ, 0.3, time.elapsed_secs() * 1.5, 0.3);
        transform.translation.y = 1.5 + (time.elapsed_secs() * 2.5).sin() * 0.25;
    }
    for entity in &hazards {
        commands.entity(entity).despawn();
    }
    for hazard in &snapshot.0.hazards {
        if hazard.ticks == 0 {
            continue;
        }
        commands.spawn((
            HazardVisual,
            Mesh3d(assets.cube.clone()),
            MeshMaterial3d(assets.hazard.clone()),
            Transform::from_xyz(hazard.position.x, 0.25, hazard.position.y)
                .with_scale(Vec3::new(1.4, 0.4, 1.4))
                .with_rotation(Quat::from_rotation_y(0.7)),
        ));
    }
    for entity in &missiles {
        commands.entity(entity).despawn();
    }
    for missile in &snapshot.0.missiles {
        let forward = missile.velocity.normalize_or_zero();
        let yaw = -forward.y.atan2(forward.x) - FRAC_PI_2;
        let position = Vec3::new(missile.position.x, 1.0, missile.position.y);
        let direction = Vec3::new(forward.x, 0.0, forward.y);
        commands.spawn((
            MissileVisual,
            Mesh3d(assets.cube.clone()),
            MeshMaterial3d(assets.white.clone()),
            Transform::from_translation(position)
                .with_scale(Vec3::new(0.4, 0.4, 1.5))
                .with_rotation(Quat::from_rotation_y(yaw)),
        ));
        commands.spawn((
            MissileVisual,
            Mesh3d(assets.cone.clone()),
            MeshMaterial3d(assets.missile.clone()),
            Transform::from_translation(position + direction * 0.9)
                .with_scale(Vec3::new(0.35, 0.8, 0.35))
                .with_rotation(Quat::from_rotation_y(yaw) * Quat::from_rotation_x(-FRAC_PI_2)),
        ));
        commands.spawn((
            MissileVisual,
            Mesh3d(assets.cube.clone()),
            MeshMaterial3d(assets.hazard.clone()),
            Transform::from_translation(position - direction * 1.3)
                .with_scale(Vec3::new(0.2, 0.2, 1.0))
                .with_rotation(Quat::from_rotation_y(yaw)),
        ));
    }
}

fn hud(
    mut contexts: EguiContexts,
    mut session: ResMut<Session>,
    snapshot: Res<Snapshot>,
) -> Result {
    if session.menu_open {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let state = &snapshot.0;
    let Some(kart) = state.karts.get(&session.player) else {
        return Ok(());
    };
    let standings = state.standings();
    let rank = standings
        .iter()
        .position(|player| *player == session.player)
        .unwrap_or(0)
        + 1;
    let content_height = (ctx.viewport_rect().height() - 64.0).max(80.0);
    egui::Window::new("Scoreboard").show(ctx, |ui| {
        egui::ScrollArea::vertical()
            .max_height(content_height)
            .show(ui, |ui| {
                ui.checkbox(&mut session.autopilot, "bot")
                    .on_hover_text("Drive and use items automatically");
                ui.separator();
                egui::Grid::new("kart_standings")
                    .striped(true)
                    .show(ui, |ui| {
                        ui.strong("Position");
                        ui.strong("Racer");
                        ui.strong("Lap");
                        ui.end_row();
                        for (index, key) in standings.iter().enumerate() {
                            let other = &state.karts[key];
                            ui.label((index + 1).to_string());
                            let you = if *key == session.player { " (you)" } else { "" };
                            ui.label(format!("{}{you}", NAMES[other.slot as usize]))
                                .on_hover_text(key.to_string());
                            ui.label(if other.finish_tick.is_some() {
                                "Finished".into()
                            } else {
                                format!("{} / {LAPS}", other.lap())
                            });
                            ui.end_row();
                        }
                    });
                ui.separator();
                let seconds = state.tick.saturating_sub(COUNTDOWN) as f32 / 60.0;
                ui.label(format!(
                    "Time: {:02}:{:05.2}",
                    seconds as u32 / 60,
                    seconds % 60.0
                ));
                ui.label(format!("Speed: {:.0} km/h", kart.speed() * 3.6));
                ui.label(format!("Ping: {:.0} ms", session.ping));
                let item = match kart.item {
                    ITEM_TURBO => "Turbo ready — press E".to_string(),
                    ITEM_BANANA => "Banana ready — press E".to_string(),
                    ITEM_MISSILE => "Missile ready — press E".to_string(),
                    _ if kart.pickup_cooldown > 0 => format!(
                        "Pickup available in {:.1}s",
                        kart.pickup_cooldown as f32 / 60.0
                    ),
                    _ => "Drive through a cyan box".to_string(),
                };
                ui.label(format!("Item: {item}"));
                if kart.stun_ticks > 0 {
                    ui.label("Spun out");
                } else if kart.boost_ticks > 0 {
                    ui.label("Boost!");
                } else {
                    ui.add(
                        egui::ProgressBar::new(kart.drift_charge as f32 / 100.0)
                            .text("Drift charge"),
                    );
                }
                if session.autopilot {
                    ui.label("Bot drives and uses items automatically.");
                }
                if state.has_ended() {
                    ui.separator();
                    ui.heading("Match over!");
                    ui.label(format!("Your position: {rank} / {}", state.karts.len()));
                    if session.online {
                        ui.label(if session.settled {
                            "Results settled."
                        } else {
                            "Waiting for on-chain settlement..."
                        });
                    } else {
                        ui.label("Enter to race again.");
                    }
                } else if kart.finish_tick.is_some() {
                    ui.separator();
                    ui.heading("Finished!");
                    ui.label(format!(
                        "Position: {rank}. Waiting for the rest of the field."
                    ));
                } else if state.tick == 0 && session.online {
                    ui.label("Waiting for the host to start the lobby...");
                } else if state.tick < COUNTDOWN {
                    ui.heading(format!(
                        "Ready in {}s",
                        (COUNTDOWN - state.tick).div_ceil(60)
                    ));
                } else if state.tick < COUNTDOWN + 60 {
                    ui.heading("Go!");
                }
                if let Some(error) = &session.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
                ui.collapsing("Controls", |ui| {
                    ui.label("WASD / arrows: drive. Space: drift, release to boost.");
                    ui.label("E: use item. R: reset. C: camera. B: bot.");
                    ui.label("Escape: back to menu.");
                });
                ui.collapsing("Minimap", |ui| {
                    draw_minimap(ui, state, &standings, session.player)
                });
                ui.separator();
                if ui.button("Back to menu").clicked() {
                    if let Some(client) = session.client.take() {
                        client.shutdown();
                    }
                    session.menu_open = true;
                    session.pending_use_item = None;
                    session.error = None;
                }
            });
    });
    Ok(())
}

fn draw_minimap(ui: &mut egui::Ui, state: &RaceState, standings: &[Pubkey], player: Pubkey) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(188.0, 188.0), egui::Sense::hover());
    let to_screen = |point: Vec2| rect.center() + egui::vec2(point.x, point.y) * 1.03;
    let points = (0..=128)
        .map(|i| to_screen(track_point(i as f32 / 128.0 * TAU)))
        .collect();
    ui.painter().add(egui::Shape::line(
        points,
        egui::Stroke::new(
            12.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ),
    ));
    for key in standings.iter().rev() {
        let kart = &state.karts[key];
        let rgb = COLORS[kart.slot as usize];
        let position = to_screen(kart.position);
        if *key == player {
            ui.painter().circle_stroke(
                position,
                7.0,
                egui::Stroke::new(2.0_f32, ui.visuals().text_color()),
            );
        }
        ui.painter().circle_filled(
            position,
            4.0,
            egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        );
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn test_session() -> Session {
        Session {
            client: None,
            player: player_key(0),
            racers: 2,
            online: false,
            autopilot: false,
            menu_open: false,
            pending_use_item: None,
            offline_on_launch: true,
            overhead: false,
            ping: 0.0,
            settled: false,
            error: None,
        }
    }

    #[test]
    fn offline_start_restart_and_menu_exit_cancel_old_backends() {
        let initial = lobby(2);
        let LobbyState::NotStarted(waiting) = &initial.state else {
            unreachable!()
        };
        let state = KartGame::new_game_from_lobby(&initial.metadata, waiting).unwrap();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<AppExit>()
            .insert_resource(ButtonInput::<KeyCode>::default())
            .insert_resource(Snapshot(state))
            .insert_resource(test_session())
            .add_systems(Startup, connect)
            .add_systems(Update, controls);
        app.update();
        let session = app.world().resource::<Session>();
        assert!(!session.menu_open && !session.online);
        assert!(session.error.is_none());
        let first = session.client.as_ref().unwrap().cancellation_token.clone();
        // Enter restarts a completed offline race and cancels the previous runtime.
        app.world_mut().resource_mut::<Snapshot>().0.tick = MAX_RACE_TICKS;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Enter);
        app.update();
        assert!(first.is_cancelled());
        let session = app.world().resource::<Session>();
        let second = session.client.as_ref().unwrap().cancellation_token.clone();
        assert!(!second.is_cancelled());
        assert_eq!(app.world().resource::<Snapshot>().0.tick, 0);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let session = app.world().resource::<Session>();
        assert!(session.menu_open && session.client.is_none());
        assert!(second.is_cancelled());
    }

    fn input_test_app() -> App {
        let initial = lobby(2);
        let LobbyState::NotStarted(waiting) = &initial.state else {
            unreachable!()
        };
        let snapshot = Snapshot(KartGame::new_game_from_lobby(&initial.metadata, waiting).unwrap());
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<AppExit>()
            .insert_resource(ButtonInput::<KeyCode>::default())
            .insert_resource(test_session())
            .insert_resource(snapshot)
            .add_systems(Update, controls);
        app
    }

    #[test]
    fn an_e_press_is_latched_but_holding_e_does_not_spend_later_pickups() {
        let mut app = input_test_app();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyE);
        app.update();
        assert!(app.world().resource::<Session>().pending_use_item.is_none());
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear_just_pressed(KeyCode::KeyE);
        app.world_mut()
            .resource_mut::<Snapshot>()
            .0
            .karts
            .get_mut(&player_key(0))
            .unwrap()
            .item = ITEM_MISSILE;
        app.update();
        assert!(
            app.world().resource::<Session>().pending_use_item.is_none(),
            "holding E before collection must not spend a new item"
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(KeyCode::KeyE);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::KeyE);
        app.update();
        assert!(app.world().resource::<Session>().pending_use_item.is_some());
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.update();
        assert!(
            app.world().resource::<Session>().pending_use_item.is_some(),
            "a short press must survive until a simulation tick consumes it"
        );
        {
            let mut snapshot = app.world_mut().resource_mut::<Snapshot>();
            let kart = snapshot.0.karts.get_mut(&player_key(0)).unwrap();
            kart.item = ITEM_TURBO;
            kart.pickup_cooldown = ITEM_PICKUP_COOLDOWN;
        }
        app.update();
        assert!(
            app.world().resource::<Session>().pending_use_item.is_none(),
            "a use-and-refill in one tick must not spend the replacement item"
        );
        app.world_mut()
            .resource_mut::<Snapshot>()
            .0
            .karts
            .get_mut(&player_key(0))
            .unwrap()
            .item = 0;
        app.update();
        assert!(app.world().resource::<Session>().pending_use_item.is_none());
    }

    #[test]
    fn rendered_boxes_follow_the_local_players_pickup_availability() {
        let mut app = input_test_app();
        app.add_systems(Update, sync_pickups);
        let box_entity = app.world_mut().spawn((Pickup, Visibility::Visible)).id();
        app.world_mut()
            .resource_mut::<Snapshot>()
            .0
            .karts
            .get_mut(&player_key(0))
            .unwrap()
            .pickup_cooldown = 120;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(box_entity),
            Some(&Visibility::Hidden)
        );
        app.world_mut()
            .resource_mut::<Snapshot>()
            .0
            .karts
            .get_mut(&player_key(0))
            .unwrap()
            .pickup_cooldown = 0;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(box_entity),
            Some(&Visibility::Visible)
        );
        app.world_mut()
            .resource_mut::<Snapshot>()
            .0
            .karts
            .get_mut(&player_key(0))
            .unwrap()
            .item = ITEM_MISSILE;
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(box_entity),
            Some(&Visibility::Hidden)
        );
    }
}
