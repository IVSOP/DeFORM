#![cfg(feature = "bin")]

use std::time::{Duration, Instant};

use deform_core::{DeformClient, accounts::lobby::LobbyState};
use kart::logic::*;
use tokio_util::sync::CancellationToken;

fn read_tick(client: &DeformClient<KartGame>) -> u32 {
    let shared = client.read_state().unwrap();
    assert!(
        shared.internal_error.is_ok(),
        "backend error: {:?}",
        shared.internal_error
    );
    match &shared.lobby.state {
        LobbyState::Ongoing(o) => o.tick_info.game_state.tick,
        LobbyState::Finished(f) => f.0.tick_info.game_state.tick,
        _ => 0,
    }
}

#[test]
fn offline_backend_drives_real_race() {
    let client = deform_offline::new_offline_client(
        player_key(0),
        lobby(2),
        kart_bot,
        8_333,
        CancellationToken::new(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while read_tick(&client) < 30 && Instant::now() < deadline {
        client
            .set_inputs(KartInputs {
                throttle: 100,
                ..Default::default()
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(read_tick(&client) >= 30);
    client.shutdown();
}

#[test]
fn reliable_finish_publishes_the_authoritative_result() {
    use std::{collections::BTreeMap, sync::Arc};

    use deform_core::{
        DeformUserLogic, TickInfo,
        accounts::lobby::{LobbyFinished, ongoing::LobbyOngoing},
    };
    use deform_quic::{
        ReliableMessage,
        server::{DeformQuicServer, auth_config::AuthConfig},
    };
    use kart::{
        network::{KartQuic, NoAuth},
        solana::anchor_client::KartAnchorClient,
    };
    use solana_sdk::signature::Keypair;
    let initial = lobby(1);
    let LobbyState::NotStarted(waiting) = &initial.state else {
        unreachable!()
    };
    let mut expected = KartGame::new_game_from_lobby(&initial.metadata, waiting).unwrap();
    expected.tick = MAX_RACE_TICKS;
    expected.karts.get_mut(&player_key(0)).unwrap().finish_tick = Some(1234);
    expected.karts.get_mut(&player_key(0)).unwrap().position = glam::Vec2::new(12.0, 34.0);
    let mut finished = initial.clone();
    finished.state = LobbyState::Finished(LobbyFinished(LobbyOngoing {
        slot: None,
        tick: MAX_RACE_TICKS as u64,
        user_logic: KartGame,
        tick_info: TickInfo {
            game_state: expected.clone(),
            inputs: BTreeMap::new(),
        },
    }));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (addr, task) = {
        let _guard = runtime.enter();
        let server = DeformQuicServer::new_with_defaults(
            &AuthConfig::DebugConfig,
            Arc::new(solana_rpc_client::nonblocking::rpc_client::RpcClient::new(
                "http://127.0.0.1:8899".into(),
            )),
            Arc::new(Keypair::new()),
            KartQuic,
            KartAnchorClient,
        )
        .unwrap();
        let endpoint =
            quinn::Endpoint::server(server.quinn_config, "127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap().to_string();
        let task = runtime.spawn(async move {
            let connection = endpoint.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = connection.accept_bi().await.unwrap();
            assert!(matches!(
                ReliableMessage::<KartQuic>::read(&mut recv).await.unwrap(),
                ReliableMessage::Identification(_)
            ));
            ReliableMessage::<KartQuic>::Authorized
                .write(&mut send)
                .await
                .unwrap();
            // No authoritative datagram or local prediction is required to finish.
            ReliableMessage::<KartQuic>::Finish(finished)
                .write(&mut send)
                .await
                .unwrap();
            connection.closed().await;
        });
        (addr, task)
    };
    let client = deform_quic::new_quic_client::<KartQuic>(
        addr,
        "localhost".into(),
        initial,
        player_key(0),
        true,
        8_333,
        NoAuth,
        CancellationToken::new(),
        None,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let shared = client.read_state().unwrap();
        assert!(shared.internal_error.is_ok(), "{:?}", shared.internal_error);
        if let LobbyState::Finished(result) = &shared.lobby.state {
            assert_eq!(result.0.tick_info.game_state, expected);
            assert_eq!(result.0.tick, MAX_RACE_TICKS as u64);
            break;
        }
        drop(shared);
        assert!(
            Instant::now() < deadline,
            "Finish did not reach the published state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    client.shutdown();
    runtime.block_on(task).unwrap();
}

#[test]
fn manual_offline_pickup_is_retained_and_can_fire_a_missile() {
    use std::collections::BTreeMap;

    use deform_core::{DeformUserLogic, TickInfo, accounts::lobby::ongoing::LobbyOngoing};
    let player = player_key(0);
    let target = player_key(1);
    let mut initial = lobby(2);
    let LobbyState::NotStarted(waiting) = &initial.state else {
        unreachable!()
    };
    let mut race = KartGame::new_game_from_lobby(&initial.metadata, waiting).unwrap();
    race.tick = COUNTDOWN + 119; // This pickup rolls a missile on the next tick.
    let angle = 0.5 / ITEM_BOX_COUNT as f32 * std::f32::consts::TAU;
    let direction = track_tangent(angle);
    let position = item_box_positions(0)[2];
    let me = race.karts.get_mut(&player).unwrap();
    me.position = position;
    me.heading = direction.y.atan2(direction.x);
    race.karts.get_mut(&target).unwrap().position = position + direction * 20.0;
    initial.state = LobbyState::Ongoing(LobbyOngoing {
        slot: None,
        tick: race.tick as u64,
        user_logic: KartGame,
        tick_info: TickInfo {
            game_state: race,
            inputs: BTreeMap::from([
                (player, KartInputs::default()),
                (target, KartInputs::default()),
            ]),
        },
    });
    let client = deform_offline::new_offline_client(
        player,
        initial,
        |_, _, _| KartInputs::default(),
        2_000,
        CancellationToken::new(),
    )
    .unwrap();
    let snapshot = || {
        let shared = client.read_state().unwrap();
        assert!(shared.internal_error.is_ok(), "{:?}", shared.internal_error);
        let LobbyState::Ongoing(ongoing) = &shared.lobby.state else {
            panic!("race is not ongoing")
        };
        ongoing.tick_info.game_state.clone()
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while snapshot().karts[&player].item == 0 {
        assert!(
            Instant::now() < deadline,
            "driving through a box without E did not collect"
        );
        client.set_inputs(KartInputs::default()).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(snapshot().karts[&player].item, ITEM_MISSILE);
    let until = snapshot().tick + 15;
    while snapshot().tick < until {
        client.set_inputs(KartInputs::default()).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        snapshot().karts[&player].item,
        ITEM_MISSILE,
        "without E, the item must stay in the slot"
    );
    while snapshot().karts[&player].item != 0 {
        assert!(Instant::now() < deadline, "fire request was not applied");
        client
            .set_inputs(KartInputs {
                use_item: true,
                ..Default::default()
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(snapshot().missiles.len(), 1);
    assert_eq!(snapshot().missiles[0].target, Some(target));
    client.shutdown();
}
