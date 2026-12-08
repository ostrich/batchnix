@echo off
echo start-%1
set "key=retained"
setlocal
set "key=local"
endlocal & echo captured-%key%
echo restored-%key%
shift
echo shift-%1
goto finish
echo unreachable
:finish
exit /b 7
