orx_ensure_uv() {
  command -v uv >/dev/null && return
  export PATH="$PATH:$HOME/.local/bin:$HOME/.cargo/bin"
  command -v uv >/dev/null && return
  echo "Installing uv"
  local output
  output=$(orx_install_uv 2>&1) && return
  echo "Couldn't install uv: $output"
  return 1
}

orx_install_uv() (
  release=https://astral.sh/uv/0.12.23
  bin="$HOME/.local/bin"
  mkdir -p "$bin" && staged=$(mktemp -d "$bin/.uv.XXXXXX") || exit
  trap 'rm -rf "$staged"' EXIT
  case "$(uname -s)" in
    MINGW* | MSYS*)
      UV_UNMANAGED_INSTALL=$(cygpath -w "$staged") \
        env -u PSModulePath -u PSMODULEPATH powershell -NoProfile -ExecutionPolicy Bypass -Command "irm $release/install.ps1 | iex"
      ;;
    *)
      limit=
      command -v timeout >/dev/null && limit="timeout 300"
      if command -v curl >/dev/null; then
        fetch="curl --proto =https --tlsv1.2 --connect-timeout 10 -LsSf"
      else
        fetch="wget -T 10 -nv -O-"
      fi
      UV_UNMANAGED_INSTALL="$staged" $limit bash -o pipefail -c "$fetch $release/install.sh | sh"
      ;;
  esac && mv -f "$staged"/* "$bin"
)

