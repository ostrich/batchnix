@echo off
set "name=before"
setlocal enabledelayedexpansion
(
    set "name=after"
    echo %name%/!name!
)
endlocal
echo %name%
call :label "two words"
for /l %%I in (1,1,3) do echo item-%%I
for /f "tokens=2 delims=," %%I in ("alpha,beta") do echo field-%%I
echo from-pipe|findstr /l from-pipe
choice /c YN /t 0 /d N >nul
if errorlevel 2 echo choice-2
echo file-content>observed.txt
type observed.txt
exit /b 0

:label
echo arg-%~1
exit /b 0
