param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('install', 'uninstall')]
    [string]$Mode,
    [Alias('ModDir')]
    [string]$TargetDir = ''
)

$ErrorActionPreference = 'Stop'
$dllName = 'erdtree_tower_preview_v145.dll'
$releaseUrl = 'https://github.com/tyh050828/erdtree-tower-gambler/releases/download/full-patch-2.6.0-v145/ErdtreeTower-2.6.0-v145-Gambler-FullPatch.zip'

function Test-ModDir([string]$dir) {
    if ([string]::IsNullOrWhiteSpace($dir) -or -not (Test-Path -LiteralPath $dir)) {
        return $false
    }
    return (Test-Path -LiteralPath (Join-Path $dir $dllName) -PathType Leaf)
}

if (Get-Process -Name 'eldenring' -ErrorAction SilentlyContinue) {
    Write-Host '[错误] 检测到 eldenring.exe 正在运行，请先完全关闭游戏再执行安装或卸载！' -ForegroundColor Red
    exit 1
}

if ($Mode -eq 'install') {
    $tempRoot = Join-Path $env:TEMP ('erdtree-gambler-fullpatch-' + [Guid]::NewGuid().ToString('N'))
    $zipFile = Join-Path $tempRoot 'ErdtreeTower-2.6.0-v145-Gambler-FullPatch.zip'
    $extractDir = Join-Path $tempRoot 'extracted'
    New-Item -ItemType Directory -Force -Path $extractDir | Out-Null

    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Write-Host '正在从 GitHub Release 下载赌徒 2.6.0 v145 完整原生补丁包...' -ForegroundColor Cyan
        Write-Host "下载地址：$releaseUrl" -ForegroundColor DarkGray
        try {
            Invoke-WebRequest -Uri $releaseUrl -OutFile $zipFile -UseBasicParsing
        } catch {
            Write-Host "[错误] 下载补丁包失败：$($_.Exception.Message)" -ForegroundColor Red
            Write-Host "请尝试手动下载：$releaseUrl" -ForegroundColor Yellow
            exit 1
        }

        Write-Host '正在解压补丁包...' -ForegroundColor Cyan
        Expand-Archive -LiteralPath $zipFile -DestinationPath $extractDir -Force

        $patchTool = Join-Path $extractDir 'patch-tool.ps1'
        if (-not (Test-Path -LiteralPath $patchTool -PathType Leaf)) {
            $nested = Get-ChildItem -LiteralPath $extractDir -Filter 'patch-tool.ps1' -Recurse -File | Select-Object -First 1
            if ($null -eq $nested) {
                throw '解压后的补丁包内未找到 patch-tool.ps1'
            }
            $patchTool = $nested.FullName
        }

        if ([string]::IsNullOrWhiteSpace($TargetDir)) {
            & $patchTool -Mode install
        } else {
            & $patchTool -Mode install -TargetDir $TargetDir
        }
        if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    } finally {
        if (Test-Path -LiteralPath $tempRoot) {
            Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
} else {
    $repoRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
    if ([string]::IsNullOrWhiteSpace($TargetDir)) {
        $candidates = @(
            $repoRoot,
            (Split-Path -Parent $repoRoot),
            'D:\APP\Game\steam\steamapps\common\ELDEN RING\MOD\黄金树爬塔',
            'D:\APP\Game\steam\steamapps\common\ELDEN RING\MOD\ErdtreeTower-v145',
            'D:\APP\Game\steam\steamapps\common\ELDEN RING\MOD\ErdtreeTower-2.6.0'
        )
        foreach ($c in $candidates) {
            if (Test-ModDir $c) {
                $TargetDir = $c
                break
            }
        }
    }

    while (-not (Test-ModDir $TargetDir)) {
        Write-Host "未自动定位到 2.6.0 正式版模组目录（需包含 $dllName）。" -ForegroundColor Yellow
        $TargetDir = Read-Host '请输入黄金树爬塔 2.6.0 (v145) 模组目录完整路径（或留空取消）'
        if ([string]::IsNullOrWhiteSpace($TargetDir)) {
            Write-Host '已取消操作。'
            exit 1
        }
        $TargetDir = $TargetDir.Trim().Trim('"')
    }

    $backupDir = Join-Path $TargetDir 'backup-gambler-orig'
    $targetDll = Join-Path $TargetDir $dllName
    $backupDll = Join-Path $backupDir $dllName
    if (-not (Test-Path -LiteralPath $backupDll -PathType Leaf)) {
        Write-Host "[错误] 未找到原版备份：$backupDll，无法自动还原。" -ForegroundColor Red
        exit 1
    }

    $assetRelativePaths = @(
        'scene-assets\class-art\gambler.png',
        'scene-assets\class-art\gambler.rgba',
        'scene-assets\reward-icons\990060.rgba',
        'scene-assets\reward-icons\990061.rgba',
        'scene-assets\reward-icons\990062.rgba',
        'scene-assets\reward-icons\990063.rgba',
        'scene-assets\reward-icons\990064.rgba'
    )

    Copy-Item -LiteralPath $backupDll -Destination $targetDll -Force
    foreach ($rel in $assetRelativePaths) {
        $dstAsset = Join-Path $TargetDir $rel
        if (Test-Path -LiteralPath $dstAsset -PathType Leaf) {
            Remove-Item -LiteralPath $dstAsset -Force
        }
        $seamlessDst = Join-Path $TargetDir ('seamless-entry\runtime\' + $rel)
        if (Test-Path -LiteralPath $seamlessDst -PathType Leaf) {
            Remove-Item -LiteralPath $seamlessDst -Force
        }
    }
    Write-Host "[完成] 已从 $backupDir 还原原版 DLL 并清理赌徒补丁资源。" -ForegroundColor Green
}