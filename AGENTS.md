# Repository instructions

## Layout and toolchains

- `crates/` is the Rust client/library workspace; its `examples/*` members are
  games. Run client/server Cargo commands there, using `crates/rust-toolchain.toml`.
- `anchor_program/` is a separate Cargo/Anchor workspace with its own lockfile
  and `rust-toolchain.toml`. The single program selects a game at compile time.
- `magicblock/` contains the shared local ephemeral validator image/config;
  `surfpool/` contains the local base-layer deployment runbooks.
- Preserve the toolchain pins, lockfile resolutions, and the matching `wincode`
  patch in both workspaces. Use workspace dependencies for new game crates.
- Preserve unrelated working-tree changes, including generated files and new
  example directories already present when work starts.

## Adding a game

Read [docs/adding-a-game.md](docs/adding-a-game.md) before adding or substantially
extending a game. A complete game integration includes the selected backends,
feature isolation, generated bindings, launch/package scripts, and Docker setup.

1. Start from Pong for offline + QUIC + fully onchain (FOC), or Shooter/Airsoft
   for a physics game with offline + QUIC and onchain lobby/settlement only.
   State which backends the new game supports.
2. Keep replayable simulation and serialized types in the game library. Gate
   rendering/UI behind `client`, headless serving behind `server`, and host-only
   dependencies behind features so an `anchor` library build can target SBF.
3. For the standard networked integration, register the optional game dependency
   and feature in `anchor_program/programs/anchor_program/Cargo.toml`; add its
   `UserLogic`, `GameState`, and `Inputs` aliases and feature-conflict checks in
   `src/state.rs`. Build with exactly one game feature and defaults disabled.
4. Add `anchor_program/build_<game>.sh` following the existing build scripts.
   Generate bindings from that game's freshly built IDL into its own crate;
   do not hand-edit `src/generated/` or generate from another game's build.
5. Wire the client/menu, instruction builder, QUIC server, optional FOC backend,
   and offline bots. Keep offline launch usable without a wallet or RPC.
6. Adapt `run.sh`, `package.sh`, `docker/localhost/`, and `docker/devnet/` for
   networked games. Keep package names, image tags, binary paths, ports, and
   tick-rate features consistent across all components.
7. Verify the logic-only, Anchor-only, headless server, and graphical feature
   builds that apply; test deterministic replay and match completion. Report
   checks requiring unavailable tools, graphics, Docker, or validators.

Adding an offline-only example can omit onchain/server infrastructure when that
is the requested scope; document those limits. Do not present a partial backend
as supported.

## Build and data conventions

- Prefer `--locked` for Cargo commands. When dependencies change, update and
  review the affected workspace lockfiles before returning to locked checks.
- Do not use `--all-features` for the Anchor program or games with mutually
  exclusive tick-rate features. Keep client, authority, and program tick periods
  and serialized layouts aligned.
- Building a different Anchor game overwrites `anchor_program/target` program/IDL
  artifacts under the same program ID. Rebuild the intended game before starting
  its local stack; these builds are not separate deployed game programs.
- Do not copy wallet/keypair contents into instructions, logs, or commits. Local
  `deploy.sh`, `dist/`, and `server.addr` files are ignored deployment artifacts;
  `package.sh` includes the admin keypair unless invoked with `--no-keypair`.
