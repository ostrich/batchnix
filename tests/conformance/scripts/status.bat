@echo off
choice /c ADWSFPQX /n /t 0 /d Q >nul
set CHOICE_EL=%ERRORLEVEL%
echo quit=[%CHOICE_EL%]
goto eof
:eof
