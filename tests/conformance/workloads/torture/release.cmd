@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "native=%TORTURE_ROOT%\native tools\audit.exe"
if /i "%~1"=="launch" goto onlyLaunch
if /i "%~1"=="parse" goto onlyParse
if /i "%~1"=="transform" goto onlyTransform
if /i "%~1"=="stage" goto onlyStage

call :launch
if errorlevel 1 exit /b 81
call :parse
if errorlevel 6 goto empty
if errorlevel 1 exit /b 82
call :transform
if errorlevel 1 exit /b 83
call :stage
if errorlevel 1 exit /b 84
"%native%" verify && goto publish || if errorlevel 23 goto rollback
exit /b 85

:publish
copy /y /b "staged\release.bin" "published\release.bin" >nul
if errorlevel 1 exit /b 86
copy /y /b "staged\release.txt" "published\release.txt" >nul
if errorlevel 1 exit /b 86
xcopy "payload\*" "published\" /S /D /U /Y /EXCLUDE:exclude.txt >"audit work\publish.log"
if errorlevel 1 exit /b 87
rd /s /q staged
echo CHECKPOINT 90 published
exit /b 0

:empty
echo CHECKPOINT 92 empty
exit /b 6

:rollback
rd /s /q staged
echo CHECKPOINT 93 rolled-back
exit /b 23

:onlyLaunch
call :launch
exit /b %ERRORLEVEL%

:onlyParse
call :parse
exit /b %ERRORLEVEL%

:onlyTransform
call :transform
exit /b %ERRORLEVEL%

:onlyStage
call :stage
exit /b %ERRORLEVEL%

:launch
setlocal DisableDelayedExpansion
pushd "%TORTURE_ROOT%\tool area!"
if errorlevel 1 exit /b 1
set "PATH=%TORTURE_ROOT%\batch tools;%TORTURE_ROOT%\native tools;%PATH%"
set "PATHEXT=.CMD;.BAT;.EXE"
where /q audit
if errorlevel 1 exit /b 2
where /f audit >"%TORTURE_ROOT%\audit work\where.txt"
call :resolve audit.cmd
set "TORTURE_SCOPE=live"
start "" /b /wait /d "%TORTURE_ROOT%\tool area!" "%native%" launch live "two words" "" "100%%"
if errorlevel 1 exit /b 3
start "" /b /wait /i /d "%TORTURE_ROOT%\tool area!" "%native%" launch initial "same argument"
if errorlevel 1 exit /b 4
start "" /b /wait audit preferred "one two"
if errorlevel 1 exit /b 5
popd
endlocal
echo(
echo CHECKPOINT 10 launched
exit /b 0

:resolve
echo lookup=[%~$PATH:1]
exit /b 0

:parse
setlocal DisableDelayedExpansion
(
    for /f "usebackq skip=1 eol=# tokens=1,2,* delims=:" %%A in ("input data\manifest.txt") do (
        set "key=%%A"
        set "value=%%B"
        set "rest=%%C"
        setlocal EnableDelayedExpansion
        echo(!key!:!value!!rest!
        endlocal
    )
) >"audit work\rows.txt"
for /f "usebackq tokens=2 delims=:" %%L in ('key:literal') do echo literal=[%%L]
for /f "usebackq tokens=1,* delims=:" %%L in (`type "audit work\rows.txt" ^| findstr /b /c:"A1:"`) do echo piped=[%%L][%%M]
call :shifted kept "take this" "leave this"
(
    echo handle-three 1>&3
    "%native%" noise >"audit work\combined.txt" 2>&1
    "%native%" noise 2>&1 >"audit work\stdout.txt"
) 3>"audit work\handle-three.txt"
findstr /b /r "[A-C][1-3]:release" "audit work\rows.txt" >"audit work\selected.txt"
set "selection=%ERRORLEVEL%"
endlocal & set "selection=%selection%"
echo CHECKPOINT 20 selection=%selection%
if "%selection%"=="1" exit /b 6
if not "%selection%"=="0" exit /b 2
exit /b 0

:shifted
shift /2
set "tail=%~2"
call echo reparsed=[%%tail%%] first=[%~1]
exit /b 0

:transform
copy /y "input data\head.dat" /a + "input data\tail.bin" /b "audit work\merged.bin" /a >nul
if errorlevel 1 exit /b 1
fc /b "audit work\merged.bin" "input data\expected.bin" >"audit work\binary-compare.txt"
if errorlevel 1 exit /b 2
find /i "release" <"audit work\selected.txt" | sort /l C /+4 /unique >"audit work\sorted.txt"
if errorlevel 1 exit /b 3
fc /l /lb2 /n "audit work\sorted.txt" "input data\expected.txt" >"audit work\text-compare.txt"
if errorlevel 1 exit /b 4
type "input data\stream.bin" 2>nul | "%native%" stream "%TORTURE_MODE%" >"audit work\stream.txt"
if errorlevel 1 exit /b 5
echo CHECKPOINT 30 transformed
exit /b 0

:stage
md staged
copy /y /b "audit work\merged.bin" "staged\release.bin" >nul
if errorlevel 1 exit /b 1
copy /y /b "audit work\sorted.txt" "staged\release.txt" >nul
if errorlevel 1 exit /b 2
dir /s /b /a:-d /o:n payload >"audit work\inventory.txt"
forfiles /p payload /s /m *.txt /d +01/03/2024 /c "cmd /d /c echo 0x22@file0x220x09@ext @relpath">"audit work\dated.txt"
if errorlevel 1 exit /b 3
xcopy "payload\*" "published\" /S /D /U /Y /L /EXCLUDE:exclude.txt >"audit work\dry-run.log"
if errorlevel 1 exit /b 4
echo CHECKPOINT 40 staged
exit /b 0
