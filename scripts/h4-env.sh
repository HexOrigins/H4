# Source this file from Bash within the H4 checkout: source scripts/h4-env.sh
# It only changes the current shell; never modifies OS-level tooling.
_h4_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_HOME="$_h4_root/.tools/cargo"
export RUSTUP_HOME="$_h4_root/.tools/rustup"
export PATH="$_h4_root/.tools/node-v26.15.1-linux-x64/bin:$_h4_root/.tools/pnpm/node_modules/.bin:$CARGO_HOME/bin:$PATH"
unset _h4_root
