# DEFORM Kart

A Mario Kart–inspired arcade racing example with an original procedural track
and karts: three laps around Coral Circuit, up to eight racers, drifting, turbo,
banana and homing missile pickups, collisions, chase/overhead cameras, standings
and a minimap.
All geometry is generated in Bevy; there are no downloaded runtime assets.

| Backend | Support |
| --- | --- |
| Offline | Local races with bots; no wallet, RPC or server required |
| QUIC | Standard DEFORM server with on-chain lobby discovery and settlement |
| Fully on-chain (FOC) | Not supported; the floating-point host simulation is not validated for SBF execution |

The program's `anchor` build contains the serialized game types for lobbies and
settlement. It cannot run a race: SBF simulation entry points return an explicit
error, FOC lobby creation is rejected by the instruction adapter, and the menu
only offers QUIC. The simulation runs at a fixed **60 Hz / 16,667 microseconds**;
there are no `20hz`/`60hz` selector features. Rebuild and restart clients and the
QUIC server together when the serialized state changes; the missile-enabled
state is not compatible with older kart binaries.

## Play offline

From the `crates/` workspace directory:

```sh
cargo run --locked -p kart --release -- run --offline
cargo run --locked -p kart --release -- run --offline --racers 8 --autopilot
```

The client uses the same Bevy desktop/system dependencies as the other graphical
examples. A first release build can take several minutes. Omit `--offline` to
open the menu; **Play Offline (vs bots)** also works without loading a wallet.

The menu follows the other examples' standard egui layout: metrics status and
bot toggle, then Keypair, Cluster/Connect, Network, Lobby and Server controls.
The movable **Scoreboard** window shows standings, speed, items and ping during
a race; expand **Controls** or **Minimap** there when needed. Lobby actions use
the same toast notifications as Pong and Shooter.

| Key | Action |
| --- | --- |
| WASD / arrow keys | Accelerate, brake/reverse, steer |
| Space + steering | Drift; charge for at least 0.6 seconds, then release to boost |
| E | Press to use a turbo, drop a banana, or fire a homing missile |
| R | Return to the last checkpoint |
| C | Toggle chase / overhead camera |
| B | Toggle autopilot |
| Enter | Restart a completed offline race |
| Escape | Return to the menu; Escape again exits |

Drive through a cyan box to collect automatically; each pickup row covers the road's width. The item stays in your slot until you press E. Boxes disappear for your
kart while its slot is full or during the four-second pickup cooldown; the HUD
shows the held item or the remaining cooldown. Autopilot uses items automatically.

Missiles home toward the nearest unfinished racer ahead (within 120 metres),
spin out an opponent on impact, and expire after three seconds. With no target,
they fly straight ahead. Your own missile cannot hit your kart.

Grass slows you down. Ordered checkpoints
prevent shortcuts and reverse finish-line farming. Finished racers retain their
place; the race ends when everyone finishes or at five minutes, including the
countdown. Leaving a race cancels its backend. A disconnected online racer stays
in the field until the race limit.

## Build the program and local stack

From the repository root, build the **kart-selected** program and regenerate its
bindings from that build's IDL:

```sh
./anchor_program/build_kart.sh
```

The script preserves the Anchor workspace compiler selection, validates the
lockfile, builds with `--no-default-features --features kart`, then runs Codama
with `crates/examples/kart` as its output directory. Do not generate kart bindings
from another game's IDL or edit `src/generated/` by hand.

The Anchor workspace has one program ID and shared `target` output. Building
another game overwrites these artifacts. Rebuild kart before launching its stack,
and run only one example stack at a time because their ports and program ID are
shared.

Local prerequisites are Docker with Compose, the program artifacts above, the
configured admin keypair at
`anchor_program/PRIVATE_DO_NOT_PUBLISH_THIS/admin.json`, and funded test wallets.
Docker Compose pulls the pinned [Surfpool 1.9.0 image](https://hub.docker.com/layers/surfpool/surfpool/1.9.0/images/sha256-dd4b3d1891b6a48c85e04de634f60a2a531f49fe409ef5f2ef274330617bdea9).
The local stack runs Surfpool on RPC/WS ports 8899/8900 and the QUIC authority on
UDP 4433. It does not need an ephemeral validator.

```sh
# From the repository root: build the image and launch two client menus + Compose.
./crates/examples/kart/run.sh

# Or start only the local stack:
./crates/examples/kart/docker/localhost/up.sh --detach
```

`run.sh` uses the workspace compiler, builds the image before launching clients,
preloads different `CLi1*.json` / `CLi2*.json` wallets if present, and cleans up its
child process groups when a client or Compose exits. It does not build the
Anchor program.

## Race online

From `crates/`, open two clients with different funded wallets:

```sh
cargo run --locked -p kart --release -- run --wallet /path/to/player-one.json
cargo run --locked -p kart --release -- run --wallet /path/to/player-two.json
```

The wallet can also come from `WALLET` or the in-app Keypair picker. In both menus,
load a keypair, choose the same Cluster and click **Connect**, then select the
same Web2 server and lobby ID. Choose **Custom** for an editable RPC URL. Create the lobby in the first client,
join it in the second, mark both players ready, refresh with **Read Lobby**, then
choose **Play Online (web2)** in both clients. **Fake network** exposes the same
optional emulated link conditions as the other examples. The standard server waits for connections
(up to its ten-second joining window), then the three-second race countdown
begins. Use a new lobby ID for the next race.

The menu shows loaded wallets by public key only and provides editable RPC and
server addresses. The Remote address resolves from `KART_SERVER_ADDR` or this
example's ignored `server.addr`. The localhost stack uses debug TLS; its menu
checkbox permits the self-signed development certificate. As with Pong, this is
a development authentication/TLS setup intended for trusted peers.

To run the headless authority directly from `crates/`:

```sh
cargo run --locked -p kart --no-default-features --features server,anchor -- \
  serve --rpc-url http://127.0.0.1:8899 --keypair /path/to/admin.json
```

`serve` also reads `PORT` (default 4433), `RPC_URL` (default Solana devnet), and
`KEYPAIR_PATH`. It uses `DeformQuicServer::init_server`, checks the deployed lobby,
and retains DEFORM's default `on_match_end` retry/settlement implementation.
Scores are `number_of_racers - finishing_rank`, with ties resolved by stable slot
order. `write_and_close` submits those scores and refunds the lobby's rent; the
shared program currently closes the account without persisting a leaderboard.

## Package / devnet

Deploy the kart-selected program to the intended cluster before starting its
server. The devnet Compose project contains only the QUIC server, with a read-only
admin mount and `${PORT:-4433}:4433/udp`; the container's internal port stays 4433.

```sh
./examples/kart/package.sh --no-keypair
# --gzip chooses gzip instead of zstd.
# PLATFORM and CARGO_BUILD_FEATURES retain the reference package.sh overrides.
```

The archive includes the resolved server image ID, Compose file, `.env`, startup
script and instructions. `package.sh` includes the admin keypair unless called
with `--no-keypair`; use that flag for credential-free archives. Generated `dist/`,
wallets, private deployment scripts and `server.addr` remain ignored/local.

## Source / features

- `src/logic.rs`: replayable serialized types, fixed-step rules, bots and smoothing.
  All gameplay decisions use stable player order. Bananas and missiles have hard bounds, and
  tests measure complete wincode `DeformAccount` wrappers against the 8,192-byte
  lobby and 1,024-byte per-player input allocations (32 buffered inputs).
- `src/client.rs` / `src/menu.rs`: graphics, wallet/lobby lifecycle, backend
  startup/shutdown and the same `DeformClient` interface for offline and QUIC.
- `src/network.rs` / `src/server.rs`: standard QUIC binding and headless startup.
- `src/solana/anchor_client.rs`: manually maintained instruction adapter;
  `src/generated/` is Codama output from the kart-selected program.

| Feature | Responsibility |
| --- | --- |
| `bin` | CLI, host backends, RPC and runtime dependencies |
| `client` | `bin` + Bevy, egui, notifications and network probes |
| `server` | `bin`; serves without a window, audio device or display |
| `anchor` | Anchor-compatible inputs/shared account types; no host application |
| `metrics` | Optional metrics sink and forwarding to enabled backends |

Defaults are `client,server,anchor`. The binary requires `bin`.

## Verification

From `crates/`:

```sh
cargo check --locked -p kart --lib --no-default-features
cargo check --locked -p kart --lib --no-default-features --features anchor
cargo check --locked -p kart --no-default-features --features server,anchor
cargo check --locked -p kart
cargo check --locked -p kart --no-default-features --features server,anchor,metrics
cargo test --locked -p kart --no-default-features
cargo test --locked -p kart --no-default-features --features server,anchor
```

Tests cover eight-bot three-lap completion, pickup collection across all lanes,
manual offline pickup/use, homing hits and expiry, box availability, latched E
presses, ordered checkpoints, reset, input merging/prediction, serialization/replay, account capacities,
settlement ordering, and the offline backend. With the kart localhost stack
running, run the explicit integration test:

```sh
cargo test --locked -p kart --no-default-features --features server,anchor \
  --test online_stack -- --ignored --nocapture
```

That test uses disposable wallets on **localhost only** to create/join/ready a
real lobby, drive two QUIC clients through a complete race, receive settlement,
and check the lobby's rent has been refunded. It does not fund or transact on a
public cluster. Docker and validator access are required.
