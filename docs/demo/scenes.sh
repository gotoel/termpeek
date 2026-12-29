# Termpeek demo recordings, made with demoshot (docs/development.md, "Demo recordings").
#
#   nix run .#media -- --check              contact sheets only, in ~/.cache/demoshot/last
#   nix run .#media -- --check layouts      one scene
#   nix run .#media                         record everything into docs/media/
#   demoshot guide                          how demoscripts work
#
# The built frontend runs in Firefox (kiosk, 1280x720) against the in-browser mock backend,
# opened with ?demo=1 (fixed clock, connected sessions, split panes, a tunnel and a transfer;
# see frontend/src/demo.ts), so nothing in a recording is a real server. The page is served
# from TERMPEEK_DIST (set by the flake) or frontend/dist (`npm run build` in frontend/ first).
#
# Positions are pixels: when the interface moves, look at the sheets of a --check run.

screen=1280x720
backdrop=ocean
formats=gif
width=960
cursor=0

PORT=1421

setup() {
  local dist=${TERMPEEK_DIST:-$PWD/../../frontend/dist}
  [[ -f $dist/index.html ]] || { echo "no built frontend at $dist (cd frontend && npm run build)" >&2; return 1; }
  launch web python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$dist"
  wait_for -t 15 'the page server' python3 -c "import urllib.request as u; u.urlopen('http://127.0.0.1:$PORT/')"
  browser "http://127.0.0.1:$PORT/?demo=1"
  sleep 5 # the demo script connects sessions and splits panes; the screen never fully settles
}

# Back to the starting state (the mock lives in memory, so a reload resets it).
fresh() {
  glide 760 707 0.2 && click # out of the terminal, which would take F5 itself
  key f5
  sleep 5 # the screen never fully settles (blinking cursors), so a fixed wait
}

# Screen positions (1280x720, Classic unless noted), measured in the built page:
GEAR=(1263 707)          # status bar, bottom right: Appearance settings (same spot in every layout)
CARD_CLASSIC=(530 268)   # Appearance > Layout cards
CARD_EDITOR=(732 268)
CARD_NATIVE=(935 268)
TAB_STAGING=(523 93)     # second tab (app-staging-01, one pane)
SB_SESSIONS=(14 165)     # Classic sidebar tabs
SB_FILES=(14 238)
SB_TRANSFERS=(14 315)
SB_TUNNELS=(14 398)
BROADCAST=(306 680)      # "Type in all panes" switch

at() { glide "$1" "$2" "${3:-0.45}" && click; } # at X Y [seconds]: move there and click
gear() { at "${GEAR[@]}"; sleep 1.2; }

# The picture at the top of the README.
scene_overview() {
  fresh
  at "${SB_SESSIONS[@]}"
  glide 760 707 0.2
  sleep 1.5
  still overview
}

# Switch layouts from the Appearance button in the bottom-right corner of the status bar.
scene_layouts() {
  fresh
  record layouts
  sleep 1.5
  gear
  at "${CARD_EDITOR[@]}"
  sleep 1.2
  key esc
  sleep 2.8
  gear
  at "${CARD_NATIVE[@]}"
  sleep 1.2
  key esc
  sleep 2.8
  gear
  at "${CARD_CLASSIC[@]}"
  sleep 1.2
  key esc
  sleep 2
  stop
}

# Split panes from the pane header buttons, then type into all of them at once.
scene_splits() {
  fresh
  at "${TAB_STAGING[@]}" 0.2
  sleep 1
  record splits
  sleep 1
  at 1218 122 # split right
  sleep 1.2
  write 'hostname' 0.08
  key enter
  sleep 1
  at 1241 122 # split the new pane down
  sleep 1.2
  write 'uptime' 0.08
  key enter
  sleep 1.2
  at "${BROADCAST[@]}"
  sleep 1
  write 'whoami' 0.1
  key enter
  sleep 2
  at "${BROADCAST[@]}"
  sleep 1.5
  stop
}

# The file browser: open a folder, go back up, then follow the terminal's folder and upload.
scene_files() {
  fresh
  record files
  sleep 1
  at "${SB_FILES[@]}"
  sleep 1.5
  glide 85 288 0.4 && dclick # config/
  sleep 1.5
  at 45 158 # up
  sleep 1.2
  at 47 214 # Follow terminal folder (opening a folder paused it)
  sleep 1
  at 520 600 # the terminal pane
  write 'cd /var/log/app' 0.07
  key enter
  sleep 2
  at 89 158 # upload
  sleep 1.5
  at "${SB_TRANSFERS[@]}"
  sleep 3
  stop
}

# Port forwarding: the tunnels panel, stop and restart a tunnel.
scene_tunnels() {
  fresh
  record tunnels
  sleep 1
  at "${SB_TUNNELS[@]}"
  sleep 1.5
  at 248 219 # stop the Grafana tunnel (127.0.0.1:3000)
  sleep 1.8
  at 248 219 # and start it again
  sleep 2.5
  stop
}
