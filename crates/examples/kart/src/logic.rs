use std::{
    collections::{BTreeMap, HashMap},
    f32::consts::TAU,
};

use deform_core::{
    DeformGameState, DeformInputs, DeformUserLogic, Pubkey, Smooth,
    accounts::lobby::{
        Lobby, LobbyMetadata, LobbyState, PlayerStatus, not_started::LobbyNotStarted,
    },
};
use glam::Vec2;
use wincode::{SchemaRead, SchemaWrite};

pub const LAPS: u32 = 3;
pub const MAX_PLAYERS: usize = 8;
pub const COUNTDOWN: u32 = 180;
pub const ROAD_HALF_WIDTH: f32 = 8.0;
pub const CHECKPOINTS: u32 = 16;
pub const DT: f32 = KartGame::TICK_RATE_MICROS as f32 / 1_000_000.0;
pub const MAX_RACE_TICKS: u32 = 60 * 300;
pub const MAX_HAZARDS: usize = 32;
pub const ITEM_BOX_COUNT: usize = 6;
pub const ITEM_BOX_LANES: [f32; 3] = [-5.0, 0.0, 5.0];
pub const ITEM_PICKUP_RADIUS: f32 = 3.0;
pub const ITEM_PICKUP_COOLDOWN: u16 = 240;
pub const ITEM_TURBO: u8 = 1;
pub const ITEM_BANANA: u8 = 2;
pub const ITEM_MISSILE: u8 = 3;
pub const MAX_MISSILES: usize = 8;
pub const MISSILE_SPEED: f32 = 70.0;
pub const MISSILE_LIFETIME: u16 = 180;

wincode::pod_wrapper! { unsafe struct PodVec2(Vec2); }

/// Positive angles run clockwise when viewed from above in the X/Z plane.
pub fn track_point(angle: f32) -> Vec2 {
    let radius = track_radius(angle);
    Vec2::new(angle.cos(), angle.sin()) * radius
}

pub fn track_radius(angle: f32) -> f32 {
    62.0 + 10.0 * (angle * 3.0).sin() + 5.0 * (angle * 2.0).cos()
}

pub fn track_tangent(angle: f32) -> Vec2 {
    (track_point(angle + 0.005) - track_point(angle - 0.005)).normalize()
}

/// Shared by the simulation and renderer so every visible box has a pickup zone.
pub fn item_box_position(index: usize) -> Vec2 {
    track_point((index as f32 + 0.5) / ITEM_BOX_COUNT as f32 * TAU)
}

pub fn item_box_positions(index: usize) -> [Vec2; 3] {
    let angle = (index as f32 + 0.5) / ITEM_BOX_COUNT as f32 * TAU;
    let tangent = track_tangent(angle);
    let sideways = Vec2::new(-tangent.y, tangent.x);
    ITEM_BOX_LANES.map(|offset| item_box_position(index) + sideways * offset)
}

pub fn angle_of(position: Vec2) -> f32 {
    position.y.atan2(position.x).rem_euclid(TAU)
}

pub fn player_key(slot: usize) -> Pubkey {
    Pubkey::new_from_array([slot as u8 + 1; 32])
}

pub fn lobby(players: usize) -> Lobby<KartGame> {
    Lobby {
        metadata: LobbyMetadata {
            id: 0,
            creator: player_key(0),
            network: Default::default(),
            bump: 0,
        },
        state: LobbyState::NotStarted(LobbyNotStarted {
            player_status: (0..players)
                .map(|slot| (player_key(slot), PlayerStatus::Ready))
                .collect(),
        }),
    }
}

#[derive(
    Default,
    Clone,
    Debug,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    // Also satisfy DeformInputs when another workspace member enables the
    // core's Anchor feature (Anchor reexports these Borsh traits).
    borsh::BorshSerialize,
    borsh::BorshDeserialize,
    SchemaRead,
    SchemaWrite,
)]
pub struct KartInputs {
    /// Quantized analog axes, clamped on the authority as well as the client.
    pub throttle: i8,
    pub steer: i8,
    pub drift: bool,
    pub use_item: bool,
    pub reset: bool,
}

impl DeformInputs for KartInputs {
    fn predict(&self) -> Self {
        Self {
            use_item: false,
            reset: false,
            ..self.clone()
        }
    }
    fn merge(&mut self, newer: &Self) {
        *self = Self {
            use_item: self.use_item || newer.use_item,
            reset: self.reset || newer.reset,
            ..newer.clone()
        };
    }
}

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, SchemaRead, SchemaWrite, Smooth)]
pub struct Kart {
    #[smooth]
    #[wincode(with = "PodVec2")]
    pub position: Vec2,
    #[wincode(with = "PodVec2")]
    pub velocity: Vec2,
    /// Unwrapped heading avoids an interpolation discontinuity at +/- pi.
    #[smooth]
    pub heading: f32,
    pub slot: u8,
    pub checkpoints: u32,
    pub drift_charge: u16,
    pub boost_ticks: u16,
    pub stun_ticks: u16,
    pub item: u8,
    pub pickup_cooldown: u16,
    pub finish_tick: Option<u32>,
}

impl Kart {
    pub fn can_pick_up_item(&self) -> bool {
        self.item == 0 && self.pickup_cooldown == 0 && self.finish_tick.is_none()
    }

    pub fn speed(&self) -> f32 {
        self.velocity.length()
    }
    pub fn lap(&self) -> u32 {
        (self.checkpoints / CHECKPOINTS + 1).min(LAPS)
    }
    pub fn progress(&self) -> f32 {
        let sector = angle_of(self.position) / TAU * CHECKPOINTS as f32;
        self.checkpoints as f32
            + (sector - (self.checkpoints % CHECKPOINTS) as f32).clamp(0.0, 0.999)
    }
}

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, SchemaRead, SchemaWrite, Smooth)]
#[smooth(decay = 0.8, max_offset = 12.0, min_offset_sq = 0.0001)]
pub struct RaceState {
    pub tick: u32,
    #[smooth]
    #[cfg_attr(
        not(target_arch = "bpf"),
        serde(serialize_with = "deform_core::pubkey_map::serialize")
    )]
    pub karts: HashMap<Pubkey, Kart>,
    pub hazards: Vec<Hazard>,
    pub missiles: Vec<Missile>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, SchemaRead, SchemaWrite)]
pub struct Missile {
    #[wincode(with = "PodVec2")]
    pub position: Vec2,
    #[wincode(with = "PodVec2")]
    pub velocity: Vec2,
    pub owner: Pubkey,
    pub target: Option<Pubkey>,
    pub ticks: u16,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, SchemaRead, SchemaWrite)]
pub struct Hazard {
    #[wincode(with = "PodVec2")]
    pub position: Vec2,
    pub owner: Pubkey,
    pub ticks: u16,
}

impl RaceState {
    pub fn standings(&self) -> Vec<Pubkey> {
        let mut keys: Vec<_> = self.karts.keys().copied().collect();
        keys.sort_by(|a, b| {
            let (a, b) = (&self.karts[a], &self.karts[b]);
            match (a.finish_tick, b.finish_tick) {
                (Some(x), Some(y)) => x.cmp(&y).then(a.slot.cmp(&b.slot)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                _ => b
                    .progress()
                    .total_cmp(&a.progress())
                    .then(a.slot.cmp(&b.slot)),
            }
        });
        keys
    }
}

impl DeformGameState for RaceState {
    fn has_ended(&self) -> bool {
        self.tick >= MAX_RACE_TICKS
            || (!self.karts.is_empty() && self.karts.values().all(|k| k.finish_tick.is_some()))
    }
}

#[derive(Clone, Debug, serde::Serialize, SchemaRead, SchemaWrite)]
pub struct KartGame;

#[derive(Clone, Debug, serde::Serialize, SchemaRead, SchemaWrite, thiserror::Error)]
pub enum KartError {
    #[error("A race needs between one and eight racers")]
    InvalidPlayers,
    #[error(
        "Kart supports offline and QUIC races, with on-chain lobbies and settlement; FOC is unavailable"
    )]
    UnsupportedNetwork,
    #[error("The race has not started")]
    LobbyNotStarted,
    #[error("Error serializing inputs: {0}")]
    SerializeInputs(String),
    #[error("Error scheduling crank: {0}")]
    ScheduleCrank(String),
    #[error("The kart simulation runs on the host, not in the SBF program")]
    SimulationUnavailable,
}

impl DeformUserLogic for KartGame {
    type Inputs = KartInputs;
    type GameState = RaceState;
    type Smoother = RaceStateSmoother;
    type Error = KartError;
    const TICK_RATE_MICROS: u64 = 16_667;
    const MAX_LOBBY_ACCOUNT_BYTES: u64 = 8_192;
    const MAX_INPUTS_ACCOUNT_BYTES: u64 = 1_024;
    const MAX_INPUTS: u64 = 32;

    fn new_from_lobby(meta: &LobbyMetadata, waiting: &LobbyNotStarted) -> Result<Self, KartError> {
        if !matches!(meta.network, deform_core::accounts::lobby::Network::Web2(_)) {
            return Err(KartError::UnsupportedNetwork);
        }
        if !(1..=MAX_PLAYERS).contains(&waiting.player_status.len()) {
            return Err(KartError::InvalidPlayers);
        }
        Ok(Self)
    }

    fn new_game_from_lobby(
        meta: &LobbyMetadata,
        waiting: &LobbyNotStarted,
    ) -> Result<RaceState, KartError> {
        #[cfg(target_arch = "bpf")]
        {
            let _ = (meta, waiting);
            Err(KartError::SimulationUnavailable)
        }
        #[cfg(not(target_arch = "bpf"))]
        {
            Self::new_from_lobby(meta, waiting)?;
            let karts = waiting
                .player_status
                .keys()
                .enumerate()
                .map(|(slot, key)| {
                    let angle = 0.025 + (slot / 2) as f32 * 0.055;
                    let lateral = if slot % 2 == 0 { -2.4 } else { 2.4 };
                    let direction = track_tangent(angle);
                    (
                        *key,
                        Kart {
                            position: track_point(angle)
                                + Vec2::new(angle.cos(), angle.sin()) * lateral,
                            heading: direction.y.atan2(direction.x),
                            slot: slot as u8,
                            ..Default::default()
                        },
                    )
                })
                .collect();
            Ok(RaceState {
                karts,
                ..Default::default()
            })
        }
    }

    fn advance_frame(
        &mut self,
        state: &RaceState,
        inputs: &BTreeMap<Pubkey, KartInputs>,
    ) -> Result<RaceState, KartError> {
        #[cfg(target_arch = "bpf")]
        {
            let _ = (state, inputs);
            Err(KartError::SimulationUnavailable)
        }
        #[cfg(not(target_arch = "bpf"))]
        {
            if state.has_ended() {
                return Ok(state.clone());
            }
            let mut next = state.clone();
            next.tick += 1;
            if next.tick <= COUNTDOWN {
                return Ok(next);
            }
            next.hazards.retain_mut(|hazard| {
                hazard.ticks = hazard.ticks.saturating_sub(1);
                hazard.ticks > 0
            });
            // Never iterate the HashMap to resolve simulation effects: order must survive
            // wincode round trips and rollback replays on independent clients.
            let mut keys: Vec<_> = next.karts.keys().copied().collect();
            keys.sort();
            let pickup_rows: [[Vec2; 3]; ITEM_BOX_COUNT] = std::array::from_fn(item_box_positions);
            for key in &keys {
                let input = inputs.get(key).cloned().unwrap_or_default();
                // Select from the previous snapshot, with a key tie-break, so
                // targeting cannot depend on HashMap order or who moved first.
                let owner = &state.karts[key];
                let forward = Vec2::new(owner.heading.cos(), owner.heading.sin());
                let target = if input.use_item && owner.item == ITEM_MISSILE {
                    keys.iter()
                        .copied()
                        .filter(|other| {
                            let relative = state.karts[other].position - owner.position;
                            *other != *key
                                && state.karts[other].finish_tick.is_none()
                                && relative.dot(forward) > 0.0
                                && relative.length_squared() < 120.0 * 120.0
                        })
                        .min_by(|a, b| {
                            state.karts[a]
                                .position
                                .distance_squared(owner.position)
                                .total_cmp(
                                    &state.karts[b].position.distance_squared(owner.position),
                                )
                                .then(a.cmp(b))
                        })
                } else {
                    None
                };
                let kart = next.karts.get_mut(key).unwrap();
                if kart.finish_tick.is_some() {
                    continue;
                }
                kart.pickup_cooldown = kart.pickup_cooldown.saturating_sub(1);
                kart.boost_ticks = kart.boost_ticks.saturating_sub(1);
                kart.stun_ticks = kart.stun_ticks.saturating_sub(1);
                if input.reset {
                    let angle =
                        (kart.checkpoints % CHECKPOINTS) as f32 / CHECKPOINTS as f32 * TAU + 0.03;
                    kart.position = track_point(angle);
                    let tangent = track_tangent(angle);
                    kart.heading = tangent.y.atan2(tangent.x);
                    kart.velocity = Vec2::ZERO;
                    kart.drift_charge = 0;
                    kart.boost_ticks = 0;
                    kart.stun_ticks = 30;
                }
                if input.use_item && kart.item != 0 {
                    match kart.item {
                        ITEM_TURBO => {
                            kart.boost_ticks = 100;
                            kart.item = 0;
                        }
                        ITEM_BANANA if next.hazards.len() < MAX_HAZARDS => {
                            let back = Vec2::new(kart.heading.cos(), kart.heading.sin());
                            next.hazards.push(Hazard {
                                position: kart.position - back * 3.0,
                                owner: *key,
                                ticks: 600,
                            });
                            kart.item = 0;
                        }
                        ITEM_MISSILE if next.missiles.len() < MAX_MISSILES => {
                            let forward = Vec2::new(kart.heading.cos(), kart.heading.sin());
                            next.missiles.push(Missile {
                                position: kart.position + forward * 2.5,
                                velocity: forward * MISSILE_SPEED,
                                owner: *key,
                                target,
                                ticks: MISSILE_LIFETIME,
                            });
                            kart.item = 0;
                        }
                        _ => {}
                    }
                }
                let speed = kart.speed();
                let drifting =
                    input.drift && speed > 10.0 && input.steer != 0 && kart.stun_ticks == 0;
                if drifting {
                    kart.drift_charge = (kart.drift_charge + 1).min(150);
                } else if kart.drift_charge > 0 {
                    if kart.drift_charge >= 35 {
                        kart.boost_ticks = kart.boost_ticks.max(kart.drift_charge.min(100));
                    }
                    kart.drift_charge = 0;
                }
                let steer = input.steer.clamp(-100, 100) as f32 / 100.0;
                kart.heading +=
                    steer * if drifting { 2.6 } else { 1.85 } * (speed / 12.0).min(1.0) * DT;
                let forward = Vec2::new(kart.heading.cos(), kart.heading.sin());
                let throttle = input.throttle.clamp(-100, 100) as f32 / 100.0;
                let angle = angle_of(kart.position);
                let offroad =
                    (kart.position.length() - track_radius(angle)).abs() > ROAD_HALF_WIDTH;
                let max_speed = if kart.stun_ticks > 0 {
                    8.0
                } else if offroad {
                    17.0
                } else if kart.boost_ticks > 0 {
                    57.0
                } else {
                    37.0
                };
                kart.velocity += forward * throttle * 27.0 * DT;
                // Low lateral grip while drifting lets the body point into the corner.
                let lateral = kart.velocity - forward * kart.velocity.dot(forward);
                kart.velocity -= lateral * if drifting { 1.6 } else { 9.0 } * DT;
                kart.velocity *= 1.0 - if throttle == 0.0 { 1.5 } else { 0.25 } * DT;
                if kart.boost_ticks > 0 && !offroad && kart.stun_ticks == 0 {
                    kart.velocity += forward * 35.0 * DT;
                }
                if kart.speed() > max_speed {
                    kart.velocity *= (max_speed / kart.speed()).max(0.94);
                }
                kart.position += kart.velocity * DT;
                // Ordered checkpoint gates prevent shortcuts and reverse finish-line farming.
                let sector = (angle_of(kart.position) / TAU * CHECKPOINTS as f32) as u32;
                if !offroad && sector == (kart.checkpoints + 1) % CHECKPOINTS {
                    kart.checkpoints += 1;
                    if kart.checkpoints >= LAPS * CHECKPOINTS {
                        kart.finish_tick = Some(next.tick);
                    }
                }
                for (index, positions) in pickup_rows.iter().enumerate() {
                    if kart.can_pick_up_item()
                        && positions
                            .iter()
                            .any(|position| kart.position.distance(*position) < ITEM_PICKUP_RADIUS)
                    {
                        kart.item =
                            1 + ((next.tick / 60 + kart.slot as u32 + index as u32) % 3) as u8;
                        kart.pickup_cooldown = ITEM_PICKUP_COOLDOWN;
                    }
                }
                for hazard in &mut next.hazards {
                    if hazard.ticks > 0
                        && hazard.owner != *key
                        && kart.position.distance(hazard.position) < 2.0
                    {
                        kart.stun_ticks = 65;
                        kart.velocity *= 0.3;
                        hazard.ticks = 0;
                    }
                }
            }
            for missile in &mut next.missiles {
                missile.ticks = missile.ticks.saturating_sub(1);
                if let Some(target) = missile.target {
                    if let Some(kart) = next
                        .karts
                        .get(&target)
                        .filter(|kart| kart.finish_tick.is_none())
                    {
                        let desired = (kart.position - missile.position).normalize_or_zero();
                        missile.velocity = missile
                            .velocity
                            .normalize_or_zero()
                            .lerp(desired, 0.3)
                            .normalize_or_zero()
                            * MISSILE_SPEED;
                    } else {
                        missile.target = None;
                    }
                }
                let previous = missile.position;
                missile.position += missile.velocity * DT;
                let segment = missile.position - previous;
                for key in &keys {
                    let kart = next.karts.get_mut(key).unwrap();
                    if *key == missile.owner || kart.finish_tick.is_some() {
                        continue;
                    }
                    // Swept collision avoids skipping a kart between fast missile ticks.
                    let t = ((kart.position - previous).dot(segment)
                        / segment.length_squared().max(0.0001))
                    .clamp(0.0, 1.0);
                    if kart.position.distance_squared(previous + segment * t) < 1.8 * 1.8 {
                        kart.stun_ticks = 90;
                        kart.boost_ticks = 0;
                        kart.velocity *= 0.25;
                        missile.ticks = 0;
                        break;
                    }
                }
            }
            next.missiles.retain(|missile| missile.ticks > 0);
            // Stable pair ordering gives identical collision results after rollback.
            for (index, a) in keys.iter().enumerate() {
                for b in &keys[index + 1..] {
                    if next.karts[a].finish_tick.is_some() || next.karts[b].finish_tick.is_some() {
                        continue;
                    }
                    let delta = next.karts[b].position - next.karts[a].position;
                    let distance = delta.length();
                    if distance < 1.7 {
                        let normal = if distance > 0.001 {
                            delta / distance
                        } else {
                            Vec2::X
                        };
                        let correction = normal * (1.7 - distance) * 0.5;
                        next.karts.get_mut(a).unwrap().position -= correction;
                        next.karts.get_mut(b).unwrap().position += correction;
                        let impulse = (next.karts[a].velocity - next.karts[b].velocity)
                            .dot(normal)
                            .max(0.0)
                            * 0.55;
                        next.karts.get_mut(a).unwrap().velocity -= normal * impulse;
                        next.karts.get_mut(b).unwrap().velocity += normal * impulse;
                    }
                }
            }
            Ok(next)
        }
    }
}

pub fn kart_bot(state: &RaceState, player: &Pubkey, _: &KartInputs) -> KartInputs {
    let Some(kart) = state.karts.get(player) else {
        return KartInputs::default();
    };
    let angle = angle_of(kart.position);
    let target = track_point(angle + 0.13 + kart.speed() * 0.0015);
    let direction = target - kart.position;
    let error = (direction.y.atan2(direction.x) - kart.heading + std::f32::consts::PI)
        .rem_euclid(TAU)
        - std::f32::consts::PI;
    KartInputs {
        throttle: 100,
        steer: (error * 150.0).clamp(-100.0, 100.0) as i8,
        use_item: kart.item != 0,
        reset: kart.position.distance(track_point(angle)) > 24.0,
        ..Default::default()
    }
}
