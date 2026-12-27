# Deploy the specified branch (default: master) to the VPS (settings: vps.config.yaml).
# Builds on the server while the current site keeps running, then
# stop -> migrate -> start -> health check. Refuses if local branch has
# unpushed commits. Usage:  .\scripts\deploy.ps1 [-Branch master]
param(
    [string]$Branch = $(if ($env:DEPLOY_BRANCH) { $env:DEPLOY_BRANCH } else { 'master' })
)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
cargo xtask deploy --branch $Branch
exit $LASTEXITCODE
