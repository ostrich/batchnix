@echo off
setlocal EnableExtensions DisableDelayedExpansion
set "step=setup"
set "quiet=/R:0 /W:0 /NP /NJH /NJS /NDL"
if exist "robo-work" goto :fail
mkdir "robo-work\source tree\nested" || goto :fail
mkdir "robo-work\source tree\empty" || goto :fail
cd "robo-work" || goto :fail
> "source tree\report & notes!.txt" echo payload with spaces
> "source tree\second.dat" echo second parallel transfer
> "source tree\nested\empty.dat" type nul
> "source tree\ignored.tmp" echo excluded source

set "step=parallel copy"
robocopy "source tree" "backup tree" /E /MT:8 /XF *.tmp /XD keep %quiet% /LOG:copy.log /V >nul
if not "%errorlevel%"=="1" goto :fail
fc /b "source tree\report & notes!.txt" "backup tree\report & notes!.txt" >nul || goto :fail
fc /b "source tree\second.dat" "backup tree\second.dat" >nul || goto :fail
fc /b "source tree\nested\empty.dat" "backup tree\nested\empty.dat" >nul || goto :fail
if not exist "backup tree\empty\." goto :fail
if exist "backup tree\ignored.tmp" goto :fail
if not exist copy.log goto :fail
for %%F in (copy.log) do set "log_size=%%~zF"
if %log_size% LEQ 0 goto :fail
echo PASS %step%

set "step=unchanged copy and append log"
robocopy "source tree" "backup tree" /E /XF *.tmp /XD keep %quiet% /LOG+:copy.log /V >nul
if not "%errorlevel%"=="0" goto :fail
for %%F in (copy.log) do if %%~zF LEQ %log_size% goto :fail
echo PASS %step%

set "step=mirror setup"
mkdir "backup tree\keep" || goto :fail
> "backup tree\ignored.tmp" echo preserved exclusion
> "backup tree\orphan.txt" echo extra file
> "backup tree\keep\local.txt" echo preserved directory

set "step=dry-run mirror"
robocopy "source tree" "backup tree" /MIR /L /XF *.tmp /XD keep %quiet% /NFL
if not "%errorlevel%"=="2" goto :fail
if not exist "backup tree\orphan.txt" goto :fail
echo PASS %step%

set "step=mirror with exclusions"
robocopy "source tree" "backup tree" /MIR /XF *.tmp /XD keep %quiet% /NFL
if not "%errorlevel%"=="2" goto :fail
if exist "backup tree\orphan.txt" goto :fail
if not exist "backup tree\ignored.tmp" goto :fail
if not exist "backup tree\keep\local.txt" goto :fail
echo PASS %step%

set "step=move selected file"
robocopy "source tree" "moved tree" "report & notes!.txt" /MOV %quiet% /NFL
if not "%errorlevel%"=="1" goto :fail
if exist "source tree\report & notes!.txt" goto :fail
if not exist "source tree\nested\empty.dat" goto :fail
fc /b "backup tree\report & notes!.txt" "moved tree\report & notes!.txt" >nul || goto :fail
echo PASS %step%
exit /b 0

:fail
echo FAIL %step% [status %errorlevel%] 1>&2
exit /b 1
