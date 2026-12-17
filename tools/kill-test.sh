#!/bin/sh
# Stops only the test instances (target/test builds and test update copies).
powershell -NoProfile -Command "Get-Process LeagueLogin -ErrorAction SilentlyContinue | Where-Object { \$_.Path -like '*\LeagueLogin\target\test\*' -or \$_.Path -like '*\lltest*' } | Stop-Process -Force"
sleep 0.5
