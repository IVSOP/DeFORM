# Adding a game

This is the integration checklist for games under `crates/examples/<game>`.
Replace `<game>` with the Cargo package name and adapt the feature sets below
to the backends and tick rate you actually implement. The runtime API is covered
in [getting-started.md](getting-started.md).

## Choose a reference and scope

| Reference | What to reuse |
| --- | --- |
| [Pong](../crates/examples/pong) | Small complete offline, QUIC, and FOC integration; preferred starting point |
| [Soccer](../crates/examples/soccer) | Larger simulation, match phases, and all three backends |
| [Shooter](../crates/examples/shooter) | Headless physics behind `physics`; offline/QUIC with Anchor lobby and settlement |
| [Airsoft](../crates/examples/shooter_airsoft) | Shooter structure plus level, graphics, audio, and asset configuration |

Decide whether the game supports FOC before copying its menus/features. The
shooters' Bevy/Avian/Tnua simulation cannot compile for SBF; their Anchor build
excludes physics and cannot run the match. Their localhost stacks therefore omit
the ephemeral validator. Standard QUIC integration still uses Solana to discover
lobbies and settle results. An offline-only game can stop at the local backend;
a chain-independent multiplayer design needs its own lobby/settlement integration.

## Create the crate and isolate features

`crates/Cargo.toml` already includes `examples/*`; a new directory with a manifest
becomes a workspace member without adding a separate member entry. Use workspace
dependencies and follow a reference game's split:

```text
crates/examples/<game>/
  Cargo.toml
  src/lib.rs                  # shared simulation, generated module, program ID
  src/<game>_logic.rs          # inputs, state, errors, traits, backend bindings
  src/main.rs                 # CLI and feature-gated commands/modules
  src/client.rs               # rendering, input sampling, backend startup/exit
  src/menu.rs                 # wallet/lobby/network selection and match lifecycle
  src/server.rs               # headless QUIC server startup
  src/solana/mod.rs
  src/solana/anchor_client.rs  # GameProgramClient implementation
  src/generated/              # Codama output from this game's Anchor IDL
  assets/                     # if needed
  run.sh
  package.sh
  docker/localhost/{Dockerfile,docker-compose.yml,build-image.sh,up.sh}
  docker/devnet/{docker-compose.yml,run.sh}
```

Use this feature contract for the standard integration; copy the concrete
dependency lists from the closest reference manifest:

| Feature | Responsibility |
| --- | --- |
| `bin` | CLI and host-side backend/runtime dependencies; binary uses `required-features = ["bin"]` |
| `client` | `bin` plus Bevy graphics, UI, optional dynamic linking, and probes |
| `server` | `bin`, with the authoritative simulation but no graphical application |
| `anchor` | Anchor serialization and `deform_core/anchor`, without enabling the host application |
| `foc` | Optional `deform_foc` client backend; omit for games without an SBF simulation |
| `physics` | Optional host simulation dependencies, as in the shooters; exclude from SBF |
| `metrics` | Optional metrics dependency and forwarding to the enabled backends |
| `20hz` / `60hz` | If using Pong/Soccer's rate selection, enable exactly one |

Gate `client.rs` and `menu.rs` with `client`, `server.rs` with `server`, and the
host instruction builder/backend bindings with `bin`. Keep FOC references gated
with `foc`. Forward optional backend features with `deform_quic?/metrics` (and
equivalents) so enabling instrumentation does not activate an unwanted backend.
Headless physics may still require Bevy core and transitive render crates;
the server must start without a window, audio device, or display.

The workspaces currently select different compilers: the pin in
`anchor_program/rust-toolchain.toml` is `1.89.0`, while
`crates/rust-toolchain.toml` selects `nightly-2026-04-03`. Keep host-only code out
of the dependency graph compiled by the SBF tools. Preserve both workspace
`wincode` patches and review both lockfiles when adding dependencies.

## Implement simulation and client lifecycle

Follow [Pong's logic](../crates/examples/pong/src/pong_logic.rs) and the complete
trait definitions in [deform_core](../crates/deform_core/src/lib.rs):

- Inputs implement `DeformInputs`, including equality, wincode schemas, and the
  required serde/conditional Anchor derives. Override `predict()` for one-shot
  actions and `merge()` when several input samples within a tick must combine.
- State implements `DeformGameState::has_ended()`. Logic implements
  `DeformUserLogic`, its associated types, `new_from_lobby()`,
  `new_game_from_lobby()`, and `advance_frame()`.
- Use a fixed `TICK_RATE_MICROS`. Store replay-critical data in serialized state,
  use stable player ordering for interactions, and avoid wall-clock reads,
  unseeded randomness, or render/audio effects in simulation. A skipped runtime
  cache must reconstruct correctly from a replayed state.
- Use `NoopSmoother` or derive `Smooth` on state and annotate visual fields.
  Keep scores, cooldowns, and other discrete gameplay fields unsmoothed.
- Size `MAX_LOBBY_ACCOUNT_BYTES`, `MAX_INPUTS_ACCOUNT_BYTES`, and `MAX_INPUTS`
  for the intended player count and input history. Measure serialized complete
  `DeformAccount` values, including ongoing/finished lobby state and wrappers;
  the program preallocates accounts before delegation. Do not assume the
  default 1024-byte limits fit a larger game.

In the client, construct one `DeformClient<YourGame>` through the selected backend,
call `set_inputs()` for input samples, and copy the published state under a short
`read_state()` lock before rendering. The backend owns tick timing. Handle lobby
completion and internal errors; shut down/cancel the backend on menu exit,
restart, or application exit. Provide an in-memory lobby, stable local player ID,
and bots for offline launch without loading a wallet or contacting RPC.

Implement `DeformQuicLogic` with the game's types, program client, auth, and
reliable-message types. Adapt Pong's `DeformQuicServer::new_with_defaults` setup
in `server.rs`. Preserve CLI `run --offline`, optional `--wallet`/`WALLET`, and
`serve` configuration through `PORT`, `RPC_URL`, and `KEYPAIR_PATH` where relevant.
Keep the server address override/file lookup game-specific when copying the
client. For assets, define a path that works outside the source directory and
include any assets needed by the packaged runtime.

## Register the game in Anchor and generate bindings

1. In `anchor_program/programs/anchor_program/Cargo.toml`, add an optional path
   dependency and a game-selector feature. For a game using Pong's rate scheme:

   ```toml
   [features]
   my_game = ["dep:my_game", "my_game/20hz"]

   [dependencies]
   my_game = { path = "../../../crates/examples/my_game", default-features = false, features = ["anchor"], optional = true }
   ```

   Omit the rate forwarding if the game uses a single fixed rate. Keep the
   dependency's defaults disabled; it must not pull in client/server/physics.
2. In `anchor_program/programs/anchor_program/src/state.rs`, add a feature-gated
   re-export of the game's types as `UserLogic`, `GameState`, and `Inputs`.
   Extend the existing pairwise conflict guard for the new feature against
   every other game selector, and update its error message. Exactly one game
   must be selected. Keep shared handlers generic through these aliases.
3. Add executable `anchor_program/build_<game>.sh` based on
   [build_pong.sh](../anchor_program/build_pong.sh). Preserve its directory
   change, pinned `RUSTUP_TOOLCHAIN`, and `cargo metadata --locked` check; then:

   ```sh
   # Within anchor_program/, after the script's toolchain/lockfile setup:
   anchor build -- --no-default-features --features <game>
   yarn install --frozen-lockfile
   yarn generate ../crates/examples/<game>
   ```

   Follow the existing argument placement: `--locked` is not passed directly
   to `build-sbf`, and another `--` would interfere with IDL arguments.
4. [generate-client.mjs](../anchor_program/generate-client.mjs) reads
   `target/idl/anchor_program.json` and renders Rust bindings into the supplied
   crate. Always pass the new crate path: the default output is Pong. Run it
   after building the intended game, review the generated diff, and keep
   manual adapters outside `src/generated/`. Rendering does not delete the
   output directory, so check for stale generated files when adapting a copy.
5. Export `generated` and `ANCHOR_PROGRAM_ID` from the library as Pong does.
   Adapt `solana/anchor_client.rs` to implement `GameProgramClient<YourGame>`:
   lobby/ready/start instructions, score extraction for settlement, input batch
   serialization, tick accounts, and crank scheduling. Preserve conversions
   between core network enums and the generated enums. Inputs travel as
   wincode bytes; lobby/input accounts use `DeformAccount`, not normal Anchor
   Borsh account decoding. Use the shared PDA helpers.

The existing Anchor configuration, `declare_id!`, and generated clients share
one program ID. Every selector builds `anchor_program.so` and the same IDL path;
building another game replaces those artifacts. Build the intended game before
launching its stack. Distinct concurrently deployed games require distinct IDs
and corresponding configuration/binding updates. A changed layout also needs a
matching deployment and compatible or newly created lobby accounts.

For FOC, implement `DeformFocLogic` and the `new_foc_client` startup path. Adapt
the menu's create/join/ready, **Start**, **Init Crank**, and play flow: starting
delegates the lobby and per-player inputs; scheduling ticks is a separate ER
transaction. Remaining input/delegation accounts must follow the lobby's sorted
player order. Resolve ER endpoints through `ValidatorNetwork` and align
`get_micros_per_slot()`, `TICK_RATE_MICROS`, and the scheduled interval with the
validator. Keep unsupported FOC options out of a QUIC-only game's playable flow.

## Add scripts and Docker support

Adapt the closest reference game's files rather than building another deployment
framework. Rename package/binary references, image tags, service/container names,
bundle names, and help text together.

- `run.sh`: keep the workspace compiler selection, image build before clients,
  two different optional wallets, and process-group cleanup. Cargo runs from
  `crates/` so the wallet picker finds local test wallets. This launcher does
  not build the Anchor program; prepare it first.
- `docker/localhost/Dockerfile`: build context is `crates/`. Preserve the pinned
  base images/compiler and locked cargo-chef build. Both `cook` and `build`
  must use the same package and `CARGO_BUILD_FEATURES`, with defaults disabled.
  Use `server,anchor,20hz` for a Pong-like 20 Hz game or the equivalent for its
  actual rate. Copy the correct binary/runtime files and run its `serve` command.
  Keep graphics/dynamic linking out of the server feature set.
- `docker/localhost/build-image.sh` and `up.sh`: keep the workspace build context
  and match the Compose image tag. Compose uses `pull_policy: never` for the
  locally built game image.
- `docker/localhost/docker-compose.yml`: mount the shared Surfpool runbooks,
  `anchor_program/target` artifacts, and admin keypair read-only as in the
  reference. The local base layer uses RPC/WS ports 8899/8900; QUIC is UDP 4433.
  Point the container server at `http://surfpool:8899`. FOC stacks also build
  `magicblock/Dockerfile` and mount its config, exposing ER RPC/WS 7799/7800.
  Keep the Surfpool image pinned by digest and check service readiness and
  dependencies when adapting Compose. The reference stacks use the
  [Surfpool 1.9.0 image](https://hub.docker.com/layers/surfpool/surfpool/1.9.0/images/sha256-dd4b3d1891b6a48c85e04de634f60a2a531f49fe409ef5f2ef274330617bdea9).
- These localhost stacks share fixed ports, service names, program artifacts,
  and the program ID. Run one at a time unless deliberately isolating them.
- `docker/devnet/docker-compose.yml` and `run.sh`: ship only the QUIC server;
  use a game-specific Compose project name, `.env` RPC/log settings, a read-only
  `admin.json` mount, and `${PORT:-4433}:4433/udp`. The image's internal port
  remains 4433 in this setup. The matching game program must already be deployed.
- `package.sh`: adapt `GAME`, tags, paths, bundle README, and feature defaults.
  Preserve `PLATFORM`, `CARGO_BUILD_FEATURES`, gzip/zstd options, and saving the
  resolved image ID used by the bundled Compose file. It includes `admin.json`
  by default; use `--no-keypair` for an archive without credentials. Keep
  generated `dist/`, private deployment scripts, wallets, and `server.addr`
  out of the change.

## Verify and document the result

For a Pong-like 20 Hz integration, run from `crates/` after resolving dependency
changes and updating the relevant lockfiles. Replace `<game>` in these commands:

```sh
cargo check --locked -p <game> --lib --no-default-features --features 20hz
cargo check --locked -p <game> --lib --no-default-features --features anchor,20hz
cargo check --locked -p <game> --no-default-features --features server,anchor,20hz
cargo check --locked -p <game>
cargo test --locked -p <game> --lib --no-default-features --features 20hz
cargo run --locked -p <game> -- run --offline
```

Adjust these commands for a fixed-rate or physics game. Test replay/serialization,
input prediction/merging, player ordering, and end-of-match/score behavior with
game-specific assertions. Add a test for worst-case account size when the game
uses preallocated onchain accounts. Check optional metrics/FOC builds if supplied.

From the repository root, run `./anchor_program/build_<game>.sh` to verify the
actual SBF/IDL build and generated client, then recheck the host builds against
the regenerated bindings. `anchor_program/tests/src/test_initialize.rs` still
references an obsolete `Initialize` instruction and another program ID; it is
not a valid integration test for the current program.

Run `bash -n` on added shell scripts and `docker compose -f <compose-file> config
--quiet` on both Compose files. Build the server image and smoke-test the local
stack with two clients: create/join/ready, play, finish, and settlement. For FOC,
also verify delegation, crank-driven advancement, and completion. Confirm the
headless image starts without a display. Report unavailable infrastructure and
any checks you could not run instead of claiming those paths were verified.

Document supported backends, controls, assets, feature/build commands, and local
prerequisites in the game's README; add it to the example lists in the root
[README](../README.md) and [getting-started.md](getting-started.md).
