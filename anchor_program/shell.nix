{
  pkgs ? import <nixpkgs> { },
}:

let
  version = (builtins.fromTOML (builtins.readFile ./Anchor.toml)).toolchain.anchor_version;
  anchor = pkgs.fetchurl {
    url = "https://github.com/otter-sec/anchor/releases/download/v${version}/anchor-${version}-x86_64-unknown-linux-gnu";
    hash = "sha256-UcFYp7ZtttmAKv5ZzXPm14koeREUtVVn3lwHMuiHcOs=";
  };

  # Agave 4.4.2 bundles cargo-build-sbf 4.5.0.
  agave = pkgs.fetchurl {
    url = "https://github.com/anza-xyz/agave/releases/download/v4.4.2/solana-release-x86_64-unknown-linux-gnu.tar.bz2";
    hash = "sha256-Fl0p+oH4oLzlfGRxJOOLPg8aA/7bspwtGX3xp4BGexs=";
  };
  tools = pkgs.runCommand "deform-tools-${version}" { } ''
    install -Dm755 ${anchor} "$out/bin/anchor"
    tar -xjf ${agave} solana-release/bin/cargo-build-sbf
    install -Dm755 solana-release/bin/cargo-build-sbf "$out/libexec/cargo-build-sbf"
  '';

  sbf = pkgs.writeShellScriptBin "cargo-build-sbf" ''
    if [[ $1 == build-sbf ]]; then shift; fi

    # Anchor 1.0.2 hardcodes v1.52. Drop it so both build commands use v1.58.
    if [[ $1 == --tools-version && $2 == v1.52 ]]; then shift 2; fi

    # Building the entire workspace pulls in host-only networking code from tests/.
    manifest=()
    if [[ -f programs/anchor_program/Cargo.toml ]]; then
      manifest=(--manifest-path programs/anchor_program/Cargo.toml)
    fi
    platform=(--tools-version v1.58)
    arch=(--arch v0) # cargo-build-sbf 4.5.0 defaults to v3.
    for arg in "$@"; do
      case "$arg" in
        --) break ;;
        --manifest-path|--manifest-path=*|--workspace) manifest=() ;;
        --tools-version|--tools-version=*) platform=() ;;
        --arch|--arch=*) arch=() ;;
      esac
    done
    exec ${tools}/libexec/cargo-build-sbf "''${manifest[@]}" "''${platform[@]}" "''${arch[@]}" "$@"
  '';
in
pkgs.mkShell {
  packages = with pkgs; [
    tools
    sbf
    rustup
    pkg-config
    openssl
    nodejs
    yarn
  ];
  RUSTUP_TOOLCHAIN = (builtins.fromTOML (builtins.readFile ./rust-toolchain.toml)).toolchain.channel;
}
