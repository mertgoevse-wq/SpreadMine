#!/usr/bin/env bash
# Klont alle Referenz-Repositories nach SpreadMine/references auf den dokumentierten Commit.
set -euo pipefail

target="${1:-$(cd "$(dirname "$0")/.." && pwd)/references}"
mkdir -p "$target"

repos=(
  "BTCRig|https://github.com/lxzcl/BTCRig.git|01b9558bebd3a551da6145db79c0d1ca417bb45b"
  "Claude-Code-Game-Studios|https://github.com/Donchitos/Claude-Code-Game-Studios.git|abc0de79d6ceb0b5d7aa693945849b3937afbe6a"
  "ESP-Miner|https://github.com/bitaxeorg/ESP-Miner.git|6175c2272b8e1f59378b2cd1731d8af1e6b72dda"
  "Hope-Hash|https://github.com/devAsmodeus/Hope-Hash.git|ec494e1145c88ff6fea32832298202faf4fa7d0e"
  "NerdMiner_v2|https://github.com/BitMaker-hub/NerdMiner_v2.git|2175ca638af77311bf6db6d81c21b5a6284209d0"
  "OmniRoute|https://github.com/cheaper-inference/OmniRoute.git|a61261846f87bfbc5bb63a01c7d2a26a6d06831d"
  "PythonSHA256dMiner|https://github.com/HugoXOX3/PythonSHA256dMiner.git|73a8c22cbb996880dcb8178e6eed5702a910219a"
  "cpuminer|https://github.com/KelvinJones/cpuminer.git|827f34dcdf122f71fce5a89e693f328cd58b983d"
  "deep-audit|https://github.com/Speedrunlab/deep-audit.git|72ed232f39906461634bef70e2989db324bc90d2"
  "gemini-cli|https://github.com/google-gemini/gemini-cli.git|eecccfcd5aff25de5e78135ca20f7abe3f566955"
  "leafminer|https://github.com/matteocrippa/leafminer.git|feae75544685a3f42ebd48d953eb631f094e29e6"
  "mempool|https://github.com/mempool/mempool.git|69e5340d3a3e8267b35eb3a2d3f7172548589f51"
  "no-slop-writing|https://github.com/Speedrunlab/no-slop-writing.git|a74e91bb413ff0b50fe3df5263f60708e55d1f73"
  "public-pool|https://github.com/benjamin-wilson/public-pool.git|96a9202c11de2c6fc8d41155e2e779912a476dc7"
  "rea|https://github.com/morluto/rea.git|41e99972894ddb509a4335b4bca82881816866da"
  "read-before-write|https://github.com/Speedrunlab/read-before-write.git|bf9ad55d0208e717200182bdf393d4d38ef493d9"
  "reverse-engineer-anything|https://github.com/Speedrunlab/reverse-engineer-anything.git|315d033c94acb08cf2155a7cf08144c138f15136"
  "reverse-engineer-anything-self-learning-loop|https://github.com/Speedrunlab/reverse-engineer-anything-self-learning-loop.git|a0b4f1ecff591100d207ddcc799bcb5bb769f031"
  "rust-bitcoin|https://github.com/rust-bitcoin/rust-bitcoin.git|dc20ce97b3d0838063464d61d0ab7e225de23256"
  "solominer|https://github.com/iceland2k14/solominer.git|7ce008ddbe856430341f8dfd18f166cc269109c9"
  "stratum|https://github.com/stratum-mining/stratum.git|e14803c993ad32ce2d371deeb05deb6499857f3f"
  "sv2-apps|https://github.com/stratum-mining/sv2-apps.git|b0701a1edb8588c878d174536319b75ef2432c44"
)

for entry in "${repos[@]}"; do
  IFS='|' read -r name url commit <<<"$entry"
  dir="$target/$name"
  if [ -d "$dir/.git" ]; then
    echo "vorhanden: $name"
    continue
  fi
  echo "klone: $name"
  if ! git clone --quiet "$url" "$dir"; then
    echo "WARNUNG: Klon fehlgeschlagen: $name" >&2
    continue
  fi
  git -C "$dir" checkout --quiet --detach "$commit" || echo "WARNUNG: Commit nicht gefunden: $name $commit" >&2
done
echo "Fertig."
