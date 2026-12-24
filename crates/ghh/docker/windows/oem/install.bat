@echo off
rem Windows runs this once, at the end of its installation (C:\OEM is a
rem copy of this folder). What it prints: C:\OEM\setup.log.
powershell -NoProfile -ExecutionPolicy Bypass -File C:\OEM\setup.ps1 > C:\OEM\setup.log 2>&1
