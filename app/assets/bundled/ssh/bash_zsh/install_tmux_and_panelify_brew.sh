# Legacy socket probe (pre-rename servers listened on socket "cute").
brew install tmux && { if tmux -Lcute ls >/dev/null 2>&1; then PANEL_TMUX_SOCKET=cute; else PANEL_TMUX_SOCKET=panel; fi; tmux -L"$PANEL_TMUX_SOCKET" -CC; } && exit
