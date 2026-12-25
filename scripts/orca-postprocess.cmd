@echo off
REM Snapmaker Orca / OrcaSlicer post-processing hook for Drawplate for Snapmaker U1.
REM Add this script path under: Process -> Others -> Post-processing Scripts.
REM On any result but PASS, --stamp also takes an old receipt out of the file.
setlocal
if "%~1"=="" (
  echo Usage: orca-postprocess.cmd ^<sliced.gcode^> [extra drawplate verify flags...] 1>&2
  exit /b 2
)
set "GCODE_PATH=%~1"
REM Read the script folder first, because shift also moves argument 0.
set "SCRIPT_DIR=%~dp0"
shift

REM pair_orca.rs resolves the verifier in the same order.
set "VERIFIER="
set "DRAWPLATE_BIN_CLEAN="
if defined DRAWPLATE_BIN set "DRAWPLATE_BIN_CLEAN=%DRAWPLATE_BIN:"=%"
if defined DRAWPLATE_BIN_CLEAN for %%F in ("%DRAWPLATE_BIN_CLEAN%") do if exist "%%~F" if not exist "%%~F\" set "VERIFIER=%%~fF"
if defined DRAWPLATE_BIN_CLEAN if not defined VERIFIER for %%F in ("%DRAWPLATE_BIN_CLEAN%" "%DRAWPLATE_BIN_CLEAN%.exe") do if not "%%~$PATH:F"=="" set "VERIFIER=%%~$PATH:F"
for %%F in ("%SCRIPT_DIR%..\drawplate.exe" "%SCRIPT_DIR%drawplate.exe") do if not defined VERIFIER if exist "%%~F" if not exist "%%~F\" set "VERIFIER=%%~fF"
if not defined VERIFIER for %%F in (drawplate.exe) do if not "%%~$PATH:F"=="" set "VERIFIER=%%~$PATH:F"
for %%F in ("%SCRIPT_DIR%..\target\release\drawplate.exe" "%SCRIPT_DIR%..\target\debug\drawplate.exe") do if not defined VERIFIER if exist "%%~F" if not exist "%%~F\" set "VERIFIER=%%~fF"
if not defined VERIFIER (
  echo drawplate.exe not found. Set DRAWPLATE_BIN or run cargo build --release -p drawplate-cli. 1>&2
  exit /b 3
)

"%VERIFIER%" verify "%GCODE_PATH%" --stamp --orca %1 %2 %3 %4 %5 %6 %7 %8 %9 1>&2
exit /b %ERRORLEVEL%
