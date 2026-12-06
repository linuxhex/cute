INSTALL_TMUX='set -e

_on_error() {
    local _msg=$(printf "{\"hook\": \"TmuxInstallFailed\", \"value\": { \"line\": \"$1\", \"command\": \"$2\" } }" | command -p od -An -v -tx1 | command -p tr -d " \n")
    printf '\''\033\120\044\144%s\234'\'' "$_msg"
    rm -rf "$HOME/.panel/tmux"
}
trap "_on_error \"\${LINENO}\" \"\$BASH_COMMAND\"" ERR

sudo pacman -Syu --noconfirm
sudo pacman -S --noconfirm tmux'

# Legacy socket probe: pre-rename builds started the remote server with -Lcute,
# and a running server's socket name cannot be renamed.
bash <<< "$INSTALL_TMUX" && _check_tmux && { if command tmux -Lcute ls >/dev/null 2>&1; then PANEL_TMUX_SOCKET=cute; else PANEL_TMUX_SOCKET=panel; fi; command tmux -L"$PANEL_TMUX_SOCKET" -CC; } && exit
