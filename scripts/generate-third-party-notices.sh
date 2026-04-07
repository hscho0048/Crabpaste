#!/usr/bin/env bash
set -euo pipefail
cargo about generate about.hbs --config about.toml > THIRD_PARTY_LICENSES.generated.md
