#!/bin/bash
set -euo pipefail

engine_dir=$(cd "$(dirname "$0")" && pwd -P)
build_dir=$(mktemp -d "${TAILSCALERELAY_TMP:-${TMPDIR:-/tmp}}/siderelay-engine.XXXXXX")
trap 'python3 -B -c "import shutil, sys; shutil.rmtree(sys.argv[1])" "$build_dir"' EXIT

sqlx_env=()
if [[ -d "$engine_dir/src-jas/.sqlx" ]]; then
    sqlx_env=(SQLX_OFFLINE=true)
else
    sqlx_db="$build_dir/sqlx.db"
    python3 -B - "$engine_dir/src-jas/migrations" "$sqlx_db" <<'PY'
import os, sqlite3, sys
mig_dir, db_path = sys.argv[1], sys.argv[2]
conn = sqlite3.connect(db_path)
for fname in sorted(os.listdir(mig_dir)):
    if fname.endswith(".sql"):
        with open(os.path.join(mig_dir, fname), "r", encoding="utf-8") as f:
            conn.executescript(f.read())
conn.commit()
conn.close()
PY
    sqlx_env=(SQLX_OFFLINE=false "DATABASE_URL=sqlite:$sqlx_db")
fi

if [[ "${SIDERELAY_BUILD_PORTAL:-0}" == 1 ]]; then
    (cd "$engine_dir/src-jas" && env LEPTOS_OUTPUT_NAME=jas "${sqlx_env[@]}" cargo leptos build --release)
    site_src=""
    for candidate in "$engine_dir/src-jas/target/site" "${CARGO_TARGET_DIR:-}/site"; do
        if [[ -n "$candidate" && -d "$candidate" ]]; then
            site_src="$candidate"
            break
        fi
    done
    if [[ -z "$site_src" ]]; then
        echo "Could not find built Leptos site directory." >&2
        exit 1
    fi
    install -d "$engine_dir/target/site"
    cp -R "$site_src/." "$engine_dir/target/site/"
    install -m 644 "$engine_dir/src-jas/README.md" "$engine_dir/target/JAS-README.md"
else
    (cd "$engine_dir/src-jas" && env LEPTOS_OUTPUT_NAME=jas "${sqlx_env[@]}" cargo build --release --locked --features ssr --no-default-features --bin jas)
fi

if [[ -d "$engine_dir/target/site" ]]; then
    for asset in jas.wasm jas.js jas.css; do
        test -s "$engine_dir/target/site/pkg/$asset"
    done
fi

target_dir=${CARGO_TARGET_DIR:-$engine_dir/src-jas/target}
if [[ "$target_dir" != /* ]]; then
    target_dir="$engine_dir/src-jas/$target_dir"
fi
install -m 755 "$target_dir/release/jas" "$engine_dir/jas"
