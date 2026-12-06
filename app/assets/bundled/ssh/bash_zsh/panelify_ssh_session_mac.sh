_find() {
    command -v "$1" >/dev/null 2>&1
}

_log() {
    _msg=$(printf "{\"hook\": \"$1\", \"value\": $2}" | command -p od -An -v -tx1 | command -p tr -d " \n")
    printf '\033\120\044\144%s\234' "$_msg"
}

_err() {
    _log RemotePanelificationIsUnavailable "$1"
}

_sd() {
    if _find brew; then
        PKG="homebrew"
    fi

    WH=$( [ -w ~ ] && echo true || echo false )

    printf '{"os": "Darwin", "pkg": "%s", "shell": "%s", "root_access": "no_root_access", "writable_home": %s}' "$PKG" "$(basename $SHELL)" $WH
}

  # _check_tmux is used in tmux install script post install!
_check_tmux() {
    TMUX="$HOME/.panel/tmux/execute_tmux.sh"
    if _find "$TMUX"; then
        _log SshTmuxInstaller "\"panel\""
    elif _find tmux; then
        TMUX="tmux"
        _log SshTmuxInstaller "\"user\""
    fi

    if [ $TMUX ]; then
        VER=$($TMUX -V 2>/dev/null | awk '{print $2}')
        if [ -z "$VER" ]; then
            _err "\"TmuxFailed\""
        elif [ "$(printf '%s\n' "$VER" "2.9" | sort -V | tail -n1)" = "2.9" ]; then
            _err "{\"UnsupportedTmuxVersion\": $(_sd)}"
        else
            return 0
        fi
    else
        _err "{\"TmuxNotInstalled\": $(_sd)}"
    fi
    return 1
}

# -L names the tmux *server socket*. Pre-rename builds started the remote server
# on socket "cute"; a live server's socket name cannot be renamed, so attach to it
# if it still exists, otherwise start/join the new "panel" server.
_check_tmux && { if $TMUX -Lcute ls >/dev/null 2>&1; then PANEL_TMUX_SOCKET=cute; else PANEL_TMUX_SOCKET=panel; fi; $TMUX -L"$PANEL_TMUX_SOCKET" -CC; } && exit
