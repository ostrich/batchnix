@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "tool=fixture tools\probe tool.exe"
set "recordCount=0"
set "invalid="
echo CHECKPOINT 10 start
mkdir work\stage
call :prepare "two words" ignored tail
if errorlevel 1 exit /b 81
echo CHECKPOINT 15 scope=[%stageLabel%]
call :drill %STRESS_DEPTH%
if errorlevel 1 exit /b 82

(
    for /f "usebackq skip=1 eol=# tokens=1,* delims=:" %%I in ("input data\manifest.txt") do (
        set "rowId=%%I"
        set "payload=%%J"
        if not defined payload (
            set "invalid=1"
        ) else (
            set /a recordCount+=1 >nul
            setlocal EnableDelayedExpansion
            echo(!rowId!:!payload!
            if "!rowId!"=="row0000" (
                for /f "usebackq tokens=1 delims=:" %%N in (`type "input data\manifest.txt" 2^>nul ^| find "row0000:" 2^>^&1`) do echo nested=[%%N]>"work\nested result.txt"
                "%tool%" record "!payload!" "literal argument"
            )
            endlocal
        )
    )
) >"work\stage\audit data.txt"
echo CHECKPOINT 20 import=%recordCount%
if defined invalid goto malformed
if "%recordCount%"=="0" goto empty

set "firstAudit="
for /f "usebackq tokens=1 delims=:" %%Q in (`type "work\stage\audit data.txt" ^| find "row0000:" 2^>nul`) do set "firstAudit=%%Q"
echo CHECKPOINT 30 first=[%firstAudit%]
if not "%firstAudit%"=="row0000" exit /b 83

(
    echo descriptor-three 1>&3
    "%tool%" noise >"work\combined.txt" 2>&1
    "%tool%" noise 2>&1 >"work\stdout-only.txt"
) 3>"work\scratch.log"

setlocal EnableDelayedExpansion
set "phase=parent"
(set "phase=child"&echo %phase% !phase!) | find "parent" >"work\pipe-group.txt"
endlocal

type "input data\manifest.txt" 2>nul | "%tool%" stream "%STRESS_PIPE%" >"work\pipe-size.txt"
if errorlevel 1 exit /b 84
echo CHECKPOINT 35 pipe-complete

call "script files\bridge.cmd" "probe tool.exe" "%stageLabel%" "quoted child" && goto publish
if errorlevel 23 goto helperFailed
exit /b 85

:publish
move /y "work\stage" "published" >nul
if errorlevel 1 exit /b 86
echo CHECKPOINT 90 commit
exit /b 0
:malformed
rmdir /s /q "work\stage"
echo CHECKPOINT 91 malformed
exit /b 5
:empty
rmdir /s /q "work\stage"
echo CHECKPOINT 92 empty
exit /b 6
:helperFailed
rmdir /s /q "work\stage"
echo CHECKPOINT 93 helper-failed
exit /b 23

:prepare
setlocal DisableDelayedExpansion
set "left=%~1"
shift /1
shift /1
set "right=%~1"
call set "combined=%%left%%-%%right%%"
endlocal & set "stageLabel=%combined%"
goto :eof

:drill
setlocal
if "%~1"=="1" (
    echo CHECKPOINT 17 deepest
    goto :eof
)
set /a next=%~1-1 >nul
call :drill %next%
endlocal
goto :eof
