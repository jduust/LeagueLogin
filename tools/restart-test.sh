#!/bin/sh
# Restarts the isolated test instance of the GUI (dev only).
powershell -NoProfile -Command "Get-Process LeagueLogin -ErrorAction SilentlyContinue | Where-Object { \$_.Path -like '*\LeagueLogin\target\test\*' -or \$_.Path -like '*\lltest*' } | Stop-Process -Force"
sleep 0.5
export LEAGUELOGIN_TEST_DIR="${LEAGUELOGIN_TEST_DIR:-$TEMP\\lltest}"
(./target/test/release/LeagueLogin.exe "$@" >/dev/null 2>&1 &)
sleep 1.5
