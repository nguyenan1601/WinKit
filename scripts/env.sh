# Bản Git Bash của env.ps1 (dùng: source scripts/env.sh).
WINKIT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ -x "$WINKIT_ROOT/.toolchain/cargo/bin/cargo.exe" ]; then
  mkdir -p "$WINKIT_ROOT/.tmp"
  export RUSTUP_HOME="$(cygpath -w "$WINKIT_ROOT/.toolchain/rustup")"
  export CARGO_HOME="$(cygpath -w "$WINKIT_ROOT/.toolchain/cargo")"
  export TEMP="$(cygpath -w "$WINKIT_ROOT/.tmp")"
  export TMP="$TEMP"
  export PATH="$WINKIT_ROOT/.toolchain/cargo/bin:$WINKIT_ROOT/.toolchain/llvm-mingw/bin:$PATH"
fi
