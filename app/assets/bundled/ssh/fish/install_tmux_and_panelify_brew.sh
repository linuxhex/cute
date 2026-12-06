brew install tmux

if test $status -eq 0
# Legacy socket probe (pre-rename servers listened on socket "cute").
    set -l PANEL_TMUX_SOCKET panel
    if tmux -Lcute ls >/dev/null 2>&1
        set PANEL_TMUX_SOCKET cute
    end
    tmux -L"$PANEL_TMUX_SOCKET" -CC
    exit
end
