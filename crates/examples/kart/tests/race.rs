use std::{collections::BTreeMap, f32::consts::TAU};

use deform_core::{DeformGameState, DeformInputs, DeformUserLogic, accounts::lobby::LobbyState};
use kart::logic::*;

fn initial(players: usize) -> RaceState {
    let lobby = lobby(players);
    let LobbyState::NotStarted(waiting) = &lobby.state else {
        unreachable!()
    };
    KartGame::new_game_from_lobby(&lobby.metadata, waiting).unwrap()
}

#[test]
fn manually_driven_karts_can_collect_across_the_road() {
    for row in 0..ITEM_BOX_COUNT {
        let angle = (row as f32 + 0.5) / ITEM_BOX_COUNT as f32 * TAU;
        let tangent = track_tangent(angle);
        let sideways = glam::Vec2::new(-tangent.y, tangent.x);
        for lane in [-7.0, -4.0, 0.0, 4.0, 7.0] {
            let mut state = initial(1);
            state.tick = COUNTDOWN;
            let kart = state.karts.get_mut(&player_key(0)).unwrap();
            kart.position = item_box_position(row) + sideways * lane - tangent * 0.5;
            kart.heading = tangent.y.atan2(tangent.x);
            kart.velocity = tangent * 37.0;
            state = KartGame
                .advance_frame(
                    &state,
                    &BTreeMap::from([(
                        player_key(0),
                        KartInputs {
                            throttle: 100,
                            ..Default::default()
                        },
                    )]),
                )
                .unwrap();
            assert_ne!(
                state.karts[&player_key(0)].item,
                0,
                "row {row}, lane {lane}: driving through the pickup row without E should collect"
            );
            for _ in 0..10 {
                state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
            }
            assert_ne!(
                state.karts[&player_key(0)].item,
                0,
                "collected item must stay held until used"
            );
        }
    }
}

#[test]
fn bots_complete_three_laps() {
    let mut state = initial(8);
    let mut game = KartGame;
    while !state.has_ended() {
        let inputs = state
            .karts
            .keys()
            .map(|key| (*key, kart_bot(&state, key, &KartInputs::default())))
            .collect();
        state = game.advance_frame(&state, &inputs).unwrap();
    }
    for kart in state.karts.values() {
        assert!(
            kart.finish_tick.is_some(),
            "slot {} did not finish; progress {}, position {:?}",
            kart.slot,
            kart.checkpoints,
            kart.position
        );
        assert_eq!(kart.checkpoints, CHECKPOINTS * LAPS);
    }
    assert!(state.tick < 12_000, "bots should finish within 200 seconds");
}

#[test]
fn replay_after_serialization_is_identical() {
    let mut state = initial(6);
    let mut game = KartGame;
    for _ in 0..1_500 {
        let inputs = state
            .karts
            .keys()
            .map(|key| (*key, kart_bot(&state, key, &KartInputs::default())))
            .collect();
        state = game.advance_frame(&state, &inputs).unwrap();
    }
    let mut replay: RaceState = wincode::deserialize(&wincode::serialize(&state).unwrap()).unwrap();
    for _ in 0..600 {
        let inputs = state
            .karts
            .keys()
            .map(|key| (*key, kart_bot(&state, key, &KartInputs::default())))
            .collect();
        state = game.advance_frame(&state, &inputs).unwrap();
        replay = game.advance_frame(&replay, &inputs).unwrap();
        assert_eq!(state, replay);
    }
}

#[test]
fn finish_line_requires_all_checkpoints_and_forward_travel() {
    let key = player_key(0);
    let mut state = initial(1);
    state.tick = COUNTDOWN;
    for sector in [15, 0, 15, 0, 8, 0] {
        let angle = (sector as f32 + 0.3) / CHECKPOINTS as f32 * TAU;
        state.karts.get_mut(&key).unwrap().position = track_point(angle);
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        assert_eq!(state.karts[&key].checkpoints, 0);
    }
    for gate in 1..=LAPS * CHECKPOINTS {
        let angle = ((gate % CHECKPOINTS) as f32 + 0.1) / CHECKPOINTS as f32 * TAU;
        state.karts.get_mut(&key).unwrap().position = track_point(angle);
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        assert_eq!(state.karts[&key].checkpoints, gate);
    }
    assert!(state.has_ended());
}

#[test]
fn drift_release_and_items_produce_boosts() {
    let key = player_key(0);
    let mut state = initial(1);
    state.tick = COUNTDOWN;
    let kart = state.karts.get_mut(&key).unwrap();
    kart.drift_charge = 60;
    kart.item = 1;
    let empty = BTreeMap::new();
    state = KartGame.advance_frame(&state, &empty).unwrap();
    assert!(state.karts[&key].boost_ticks >= 60);
    state = KartGame
        .advance_frame(
            &state,
            &BTreeMap::from([(
                key,
                KartInputs {
                    use_item: true,
                    ..Default::default()
                },
            )]),
        )
        .unwrap();
    assert_eq!(state.karts[&key].boost_ticks, 100);
    assert_eq!(state.karts[&key].item, 0);
}

#[test]
fn banana_hits_other_kart_but_not_owner() {
    let mut state = initial(2);
    state.tick = COUNTDOWN;
    let a = player_key(0);
    let b = player_key(1);
    let owner = state.karts.get_mut(&a).unwrap();
    owner.item = 2;
    let hazard_pos =
        owner.position - glam::Vec2::new(owner.heading.cos(), owner.heading.sin()) * 3.0;
    state.karts.get_mut(&b).unwrap().position = hazard_pos;
    state = KartGame
        .advance_frame(
            &state,
            &BTreeMap::from([(
                a,
                KartInputs {
                    use_item: true,
                    ..Default::default()
                },
            )]),
        )
        .unwrap();
    assert_eq!(state.karts[&a].stun_ticks, 0);
    assert!(state.karts[&b].stun_ticks > 0);
}

#[test]
fn prediction_clears_one_shot_buttons_and_merge_keeps_them() {
    let input = KartInputs {
        throttle: 100,
        drift: true,
        use_item: true,
        reset: true,
        ..Default::default()
    };
    let predicted = input.predict();
    assert!(!predicted.use_item && !predicted.reset);
    assert_eq!(predicted.throttle, 100);
    assert!(predicted.drift);
    let mut merged = input;
    merged.merge(&KartInputs::default());
    assert!(merged.use_item && merged.reset);
    assert_eq!(merged.throttle, 0);
}

#[test]
fn reset_returns_to_last_checkpoint_without_granting_progress() {
    let key = player_key(0);
    let mut state = initial(1);
    state.tick = COUNTDOWN;
    let kart = state.karts.get_mut(&key).unwrap();
    kart.checkpoints = 7;
    kart.position = glam::Vec2::new(500.0, 500.0);
    state = KartGame
        .advance_frame(
            &state,
            &BTreeMap::from([(
                key,
                KartInputs {
                    reset: true,
                    ..Default::default()
                },
            )]),
        )
        .unwrap();
    let kart = &state.karts[&key];
    assert_eq!(kart.checkpoints, 7);
    assert!(kart.position.distance(track_point(angle_of(kart.position))) < 0.1);
}

#[test]
fn preallocated_accounts_fit_the_worst_case() {
    use deform_core::{
        TickInfo,
        accounts::{
            DeformAccount,
            inputs::InputsAccount,
            lobby::{LobbyFinished, ongoing::LobbyOngoing},
        },
    };
    let mut state = initial(MAX_PLAYERS);
    state.tick = MAX_RACE_TICKS;
    for kart in state.karts.values_mut() {
        kart.finish_tick = Some(MAX_RACE_TICKS);
    }
    state.hazards = (0..MAX_HAZARDS)
        .map(|_| Hazard {
            position: glam::Vec2::ZERO,
            owner: player_key(0),
            ticks: u16::MAX,
        })
        .collect();
    state.missiles = (0..MAX_MISSILES)
        .map(|_| Missile {
            position: glam::Vec2::ZERO,
            velocity: glam::Vec2::X * MISSILE_SPEED,
            owner: player_key(0),
            target: Some(player_key(1)),
            ticks: MISSILE_LIFETIME,
        })
        .collect();
    let input = KartInputs {
        throttle: 100,
        steer: 100,
        drift: true,
        use_item: true,
        reset: true,
    };
    let mut maximum_lobby = lobby(MAX_PLAYERS);
    let ongoing = LobbyOngoing {
        slot: Some(u64::MAX),
        tick: u64::MAX,
        user_logic: KartGame,
        tick_info: TickInfo {
            game_state: state,
            inputs: (0..MAX_PLAYERS)
                .map(|i| (player_key(i), input.clone()))
                .collect(),
        },
    };
    for lobby_state in [
        LobbyState::Ongoing(ongoing.clone()),
        LobbyState::Finished(LobbyFinished(ongoing)),
    ] {
        maximum_lobby.state = lobby_state;
        let size = wincode::serialize(&DeformAccount::Lobby(maximum_lobby.clone()))
            .unwrap()
            .len();
        assert!(
            size as u64 <= KartGame::MAX_LOBBY_ACCOUNT_BYTES,
            "lobby uses {size} bytes"
        );
        #[cfg(feature = "bin")]
        if matches!(maximum_lobby.state, LobbyState::Finished(_)) {
            let finish = deform_quic::ReliableMessage::<kart::network::KartQuic>::Finish(
                maximum_lobby.clone(),
            );
            assert!(
                wincode::serialize(&finish).unwrap().len() <= 4096,
                "final results must also fit the reliable control message limit"
            );
        }
    }
    let mut inputs = InputsAccount::<KartGame>::new(u64::MAX, player_key(0), u8::MAX);
    inputs.inputs = (0..KartGame::MAX_INPUTS)
        .map(|tick| (tick, input.clone()))
        .collect();
    let size = wincode::serialize(&DeformAccount::Inputs(inputs))
        .unwrap()
        .len();
    assert!(
        size as u64 <= KartGame::MAX_INPUTS_ACCOUNT_BYTES,
        "inputs use {size} bytes"
    );
}

#[test]
fn unsupported_foc_lobbies_are_rejected() {
    let mut initial = lobby(2);
    initial.metadata.network =
        deform_core::accounts::lobby::Network::FullyOnChain(Default::default());
    let LobbyState::NotStarted(waiting) = &initial.state else {
        unreachable!()
    };
    assert!(matches!(
        KartGame::new_from_lobby(&initial.metadata, waiting),
        Err(KartError::UnsupportedNetwork)
    ));
}

#[cfg(feature = "bin")]
#[test]
fn settlement_uses_final_standings_and_stable_ties() {
    use deform_core::{
        TickInfo, accounts::lobby::ongoing::LobbyOngoing, game_program_client::GameProgramClient,
    };
    use kart::{
        generated::instructions::WriteAndCloseInstructionArgs,
        solana::anchor_client::KartAnchorClient,
    };
    let mut state = initial(3);
    state.karts.get_mut(&player_key(0)).unwrap().finish_tick = Some(1000);
    state.karts.get_mut(&player_key(1)).unwrap().finish_tick = Some(900);
    state.karts.get_mut(&player_key(2)).unwrap().finish_tick = Some(1000);
    let expected = vec![player_key(1), player_key(0), player_key(2)];
    assert_eq!(state.standings(), expected);
    let mut finished = lobby(3);
    finished.state = LobbyState::Ongoing(LobbyOngoing {
        slot: None,
        tick: 1001,
        user_logic: KartGame,
        tick_info: TickInfo {
            game_state: state,
            inputs: BTreeMap::new(),
        },
    });
    let ix = KartAnchorClient
        .write_and_close_ix(player_key(0), player_key(0), player_key(0), &finished)
        .unwrap();
    let args: WriteAndCloseInstructionArgs = borsh::from_slice(&ix.data[8..]).unwrap();
    assert_eq!(
        args.scores
            .iter()
            .map(|score| score.player)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        args.scores
            .iter()
            .map(|score| score.score)
            .collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
}

#[test]
fn pickup_rows_offer_all_three_items_and_respect_inventory_and_cooldown() {
    let key = player_key(0);
    for (tick, expected) in [
        (COUNTDOWN, ITEM_TURBO),
        (COUNTDOWN + 59, ITEM_BANANA),
        (COUNTDOWN + 119, ITEM_MISSILE),
    ] {
        let mut state = initial(1);
        state.tick = tick;
        state.karts.get_mut(&key).unwrap().position = item_box_positions(0)[0];
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        assert_eq!(state.karts[&key].item, expected);
        assert_eq!(state.karts[&key].pickup_cooldown, ITEM_PICKUP_COOLDOWN);
        let old_item = state.karts[&key].item;
        state.karts.get_mut(&key).unwrap().pickup_cooldown = 0;
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        assert_eq!(
            state.karts[&key].item, old_item,
            "a full inventory must not be replaced"
        );
        let kart = state.karts.get_mut(&key).unwrap();
        kart.item = 0;
        kart.pickup_cooldown = 2;
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        assert_eq!(state.karts[&key].item, 0);
        assert!(!state.karts[&key].can_pick_up_item());
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        assert_ne!(
            state.karts[&key].item, 0,
            "box becomes collectible when cooldown expires"
        );
    }
}

#[test]
fn missile_homes_hits_an_opponent_and_replays_identically() {
    let owner = player_key(0);
    let target = player_key(1);
    let mut state = initial(2);
    state.tick = COUNTDOWN;
    let shooter = state.karts.get_mut(&owner).unwrap();
    shooter.position = glam::Vec2::ZERO;
    shooter.heading = 0.0;
    shooter.item = ITEM_MISSILE;
    let victim = state.karts.get_mut(&target).unwrap();
    victim.position = glam::Vec2::new(18.0, 6.0);
    victim.velocity = glam::Vec2::new(0.0, 3.0);
    let fire = BTreeMap::from([(
        owner,
        KartInputs {
            use_item: true,
            ..Default::default()
        },
    )]);
    state = KartGame.advance_frame(&state, &fire).unwrap();
    assert_eq!(state.karts[&owner].item, 0);
    assert_eq!(state.missiles.len(), 1);
    assert_eq!(state.missiles[0].target, Some(target));
    assert!(
        state.missiles[0].velocity.y > 0.0,
        "missile should steer toward the target"
    );
    let mut replay: RaceState = wincode::deserialize(&wincode::serialize(&state).unwrap()).unwrap();
    for _ in 0..120 {
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
        replay = KartGame.advance_frame(&replay, &BTreeMap::new()).unwrap();
        assert_eq!(state, replay);
        assert_eq!(
            state.karts[&owner].stun_ticks, 0,
            "missile must not hit its owner"
        );
        if state.karts[&target].stun_ticks > 0 {
            assert!(state.missiles.is_empty(), "missile is removed on impact");
            return;
        }
    }
    panic!("homing missile never hit the nearby opponent");
}

#[test]
fn missile_without_target_flies_forward_and_expires() {
    let owner = player_key(0);
    let mut state = initial(1);
    state.tick = COUNTDOWN;
    state.karts.get_mut(&owner).unwrap().item = ITEM_MISSILE;
    state = KartGame
        .advance_frame(
            &state,
            &BTreeMap::from([(
                owner,
                KartInputs {
                    use_item: true,
                    ..Default::default()
                },
            )]),
        )
        .unwrap();
    assert_eq!(state.missiles.len(), 1);
    assert_eq!(state.missiles[0].target, None);
    let first = state.missiles[0].position;
    let velocity = state.missiles[0].velocity;
    state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
    assert!((state.missiles[0].position - first).dot(velocity) > 0.0);
    for _ in 0..MISSILE_LIFETIME {
        state = KartGame.advance_frame(&state, &BTreeMap::new()).unwrap();
    }
    assert!(state.missiles.is_empty());
    assert_eq!(state.karts[&owner].stun_ticks, 0);
}
