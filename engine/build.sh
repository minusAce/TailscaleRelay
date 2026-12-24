#!/bin/bash
set -euo pipefail

engine_dir=$(cd "$(dirname "$0")" && pwd -P)
build_dir=$(mktemp -d "${TAILSCALERELAY_TMP:-${TMPDIR:-/tmp}}/tailscalerelay-engine.XXXXXX")
trap 'python3 -B -c "import shutil, sys; shutil.rmtree(sys.argv[1])" "$build_dir"' EXIT

# Bypass Binaryen wasm-opt (version_123 fails in Docker with empty stderr on Rust 1.95 WASM output).
# rustc's wasm-release profile already optimizes the WASM binary.
mkdir -p "$build_dir/bin"
cat > "$build_dir/bin/wasm-opt" <<'SHIM'
#!/bin/sh
if [ "${1:-}" = "--version" ] || [ "${1:-}" = "-v" ]; then
    echo "wasm-opt version 123"
    exit 0
fi
in=""
out=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o|--output) out="$2"; shift 2 ;;
        -o*) out="${1#-o}"; shift ;;
        --output=*) out="${1#--output=}"; shift ;;
        -*) shift ;;
        *) in="$1"; shift ;;
    esac
done
if [ -n "$in" ] && [ -n "$out" ] && [ "$in" != "$out" ]; then
    cp -f "$in" "$out"
fi
exit 0
SHIM
chmod +x "$build_dir/bin/wasm-opt"
export PATH="$build_dir/bin:$PATH"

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

if [[ "${TAILSCALERELAY_BUILD_PORTAL:-0}" == 1 ]]; then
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
