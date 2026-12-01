param([string]$Qemu = "qemu-system-x86_64", [switch]$Release)
$ErrorActionPreference = "Stop"
Push-Location $PSScriptRoot
$p = $null
try {
    $profile = if ($Release) { "release" } else { "debug" }
    if ($Release) { cargo image --release } else { cargo image }
    if ($LASTEXITCODE) { throw "Kernel image build failed" }
    $disk = "target/x86_64-unknown-none/$profile/bootimage-kernel.bin"
    if (!(Test-Path -LiteralPath $disk)) { throw "Missing $disk" }
    if (!(Get-Command $Qemu -ErrorAction SilentlyContinue)) {
        $localQemu = Join-Path $PSScriptRoot "target\qemu-portable\qemu-system-x86_64.exe"
        if (Test-Path $localQemu) { $Qemu = $localQemu }
        else { $Qemu = Join-Path $env:ProgramFiles "qemu\qemu-system-x86_64.exe" }
    }
    $log = "target/phase7a-$profile-$([Guid]::NewGuid()).log"
    $start = New-Object Diagnostics.ProcessStartInfo
    $start.FileName = (Get-Command $Qemu).Source
    $start.WorkingDirectory = $PSScriptRoot
    $start.Arguments = "-machine pc,accel=tcg -m 128M -drive format=raw,file=$disk -display none -serial file:$log -monitor stdio -no-reboot"
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $p = [Diagnostics.Process]::Start($start)
    $p.BeginOutputReadLine()
    function Wait-Serial([string]$pattern) {
        $deadline = [DateTime]::UtcNow.AddSeconds(45)
        do {
            if ((Test-Path $log) -and ((Get-Content -Raw $log) -match $pattern)) { return }
            if ($p.HasExited) { break }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        throw "Missing guest output '$pattern'. Serial log: $log"
    }
    Wait-Serial "READY keyboard"
    Wait-Serial "EFER.NXE=1 CR0.WP=1"
    Wait-Serial "PASS boot W\^X mapping and executable-alias audit"
    foreach ($mark in @("PASS heap","INT3 handled","PASS breakpoint resumed","PASS timer")) { Wait-Serial $mark }
    foreach ($key in @("o","k","ret")) {
        $p.StandardInput.WriteLine("sendkey $key")
        $p.StandardInput.Flush()
        Start-Sleep -Milliseconds 170
    }
    Wait-Serial "(?m)^compos> ok\r?$"
    function Read-Vga([string]$extension) {
    $vga = [IO.Path]::ChangeExtension($log, $extension)
    $p.StandardInput.WriteLine(('pmemsave 0xb8000 4000 "{0}"' -f $vga))
    $p.StandardInput.Flush()
    $deadline = [DateTime]::UtcNow.AddSeconds(5)
    while (!(Test-Path $vga) -or (Get-Item $vga).Length -lt 4000) {
        if ([DateTime]::UtcNow -gt $deadline) { throw "VGA snapshot timed out" }
        Start-Sleep -Milliseconds 100
    }
    return ,([IO.File]::ReadAllBytes((Resolve-Path $vga)))
    }
    $cells = Read-Vga "vga"
    $screen = -join $(for ($i = 0; $i -lt 4000; $i += 2) { [char]$cells[$i] })
    if (!$screen.Contains("READY keyboard") -or !$screen.Contains("ok")) { throw "VGA echo missing" }
    Write-Host "PASS VGA text memory"
    Write-Host "PASS PS/2 typing"
    $keyNames = @{
        '-' = 'minus'; '=' = 'equal'; ',' = 'comma';
        ' ' = 'spc'; '.' = 'dot'; '_' = 'shift-minus'; '(' = 'shift-9'; ')' = 'shift-0';
        '{' = 'shift-bracket_left'; '}' = 'shift-bracket_right'; ';' = 'semicolon'
    }
    function Invoke-Guest([string]$command, [string[]]$patterns) {
        $offset = (Get-Item $log).Length
        foreach ($ch in $command.ToCharArray()) {
            $key = [string]$ch
            if ($keyNames.ContainsKey($key)) { $key = $keyNames[$key] }
            $p.StandardInput.WriteLine("sendkey $key 10")
            $p.StandardInput.Flush()
            Start-Sleep -Milliseconds 50
        }
        $p.StandardInput.WriteLine("sendkey ret 10")
        $p.StandardInput.Flush()
        $deadline = [DateTime]::UtcNow.AddSeconds(30)
        do {
            $stream = [IO.File]::Open((Resolve-Path $log), 'Open', 'Read', 'ReadWrite')
            try {
                $stream.Position = $offset
                $reader = [IO.StreamReader]::new($stream)
                $result = $reader.ReadToEnd()
            } finally { $stream.Dispose() }
            if ($result.EndsWith("compos> ")) { break }
            if ($p.HasExited) { throw "Guest exited during $command. See $log" }
            Start-Sleep -Milliseconds 100
        } while ([DateTime]::UtcNow -lt $deadline)
        if (!$result.EndsWith("compos> ")) { throw "Shell failed to return after $command. See $log" }
        foreach ($pattern in $patterns) {
            if ($result -notmatch $pattern) { throw "$command missing /$pattern/. See $log" }
        }
        return $result
    }
    $files = @('fib.vlang','bad_type.vlang','infinite.vlang','divzero.vlang','vga_demo.vlang')
    $null = Invoke-Guest 'ls' $files
    $null = Invoke-Guest 'help' @('inspect FILE','run FILE')
    $null = Invoke-Guest 'cat fib.vlang' @('fn fib','return a;')
    foreach ($file in $files) {
        if ($file -eq 'bad_type.vlang') {
            foreach ($cmd in @('inspect','compile','run')) {
                $null = Invoke-Guest "$cmd $file" @('bad_type\.vlang:2:\d+: expected I64, found Bool')
            }
        } else {
            $target = if ($file -eq 'vga_demo.vlang') { "--cap=print,vga $file" } else { $file }
            $null = Invoke-Guest "inspect $target" @('Tokens','AST','Verifier','Bytecode','fn main')
            $null = Invoke-Guest "compile $target" @("Compiled $file")
        }
    }
    $null = Invoke-Guest 'run fib.vlang' @('(?m)^55\r?$','Finished fib')
    $before = Invoke-Guest 'mem' @('Heap (\d+) used')
    $null = Invoke-Guest 'run infinite.vlang' @('Task fault.*OutOfGas')
    $null = Invoke-Guest 'run divzero.vlang' @('Task fault.*DivideByZero')
    $after = Invoke-Guest 'mem' @('Heap (\d+) used')
    if ([regex]::Match($before,'Heap \d+ used').Value -ne [regex]::Match($after,'Heap \d+ used').Value) {
        throw "Task memory was not reclaimed. See $log"
    }
    $null = Invoke-Guest 'run --cap=print,vga vga_demo.vlang' @('(?m)^true\r?$','Finished vga_demo')
    $cells = Read-Vga "draw.vga"
    $red = 0
    for ($i=1; $i -lt 4000; $i+=2) { if ($cells[$i] -eq 64) { $red++ } }
    if ($red -ne 80) { throw "Expected 80 drawn VGA cells, found $red" }
    $null = Invoke-Guest 'write local.vlang fn main(){kprint(7);}' @('Wrote local.vlang')
    $null = Invoke-Guest 'run local.vlang' @('(?m)^7\r?$')
    $null = Invoke-Guest 'write local.vlang fn main(){kprint(8);}' @('Wrote local.vlang')
    $null = Invoke-Guest 'run local.vlang' @('(?m)^8\r?$')
    $null = Invoke-Guest 'clear' @()
    Write-Host "PASS Phase 3 shell, demos and live edits"
    $baseline = Invoke-Guest 'mem' @('Last fault released [1-9]\d* VM bytes')
    $null = Invoke-Guest 'spawn infinite.vlang infinite.vlang divzero.vlang' @('Started')
    $rows = Invoke-Guest 'ps' @('DivideByZero')
    $active = [regex]::Matches($rows,'(?m)^\d+ Ready [1-9]\d* [1-9]\d* 0 [1-9]\d* infinite\.vlang')
    if ($active.Count -ne 2) { throw "Expected two live tasks with gas consumed and private memory. See $log" }
    $null = Invoke-Guest 'wait' @()
    $rows = Invoke-Guest 'ps' @('OutOfGas 1024 0 [1-9]\d*')
    $final = Invoke-Guest 'mem' @('Last fault released [1-9]\d* VM bytes')
    if ([regex]::Match($baseline,'Heap \d+ used').Value -ne [regex]::Match($final,'Heap \d+ used').Value) {
        throw "Concurrent task leak. See $log"
    }
    foreach ($trial in 1..2) {
        $sample = Invoke-Guest 'bench 501' @('501 paired samples','path min median max')
        if ($sample -notmatch 'Median speedup .*: -?\d+\.\d+%' -or $sample -notmatch 'checksum 136') {
            throw "Missing bounds benchmark result. See $log"
        }
        foreach ($path in @('int80','direct','bounds-off','bounds-on','seal-flush','native','bytecode')) {
            $row = [regex]::Match($sample,"(?m)^$path (\d+) (\d+) (\d+)\r?$")
            if (!$row.Success) { throw "Missing $path samples" }
            $min,$median,$max = $row.Groups[1..3] | ForEach-Object { [long]$_.Value }
            if ($min -le 0 -or $median -lt $min -or $max -lt $median) { throw "Invalid $path statistics" }
            Write-Host "Trial $trial $path $min $median $max"
        }
    }
    Write-Host "PASS Phase 4 scheduling, fault reclamation and benchmark. Log: $log"
    $denied = 'cap_vga\.vlang:4:9: CapabilityDenied: kdraw requires vga; granted print,timer'
    $null = Invoke-Guest 'run cap_vga.vlang' @($denied)
    $null = Invoke-Guest 'compile --cap=print,vga cap_vga.vlang' @('Compiled cap_vga')
    $null = Invoke-Guest 'run --cap=print,vga cap_vga.vlang' @('(?m)^16\r?$','Finished cap_vga')
    $cells = Read-Vga "caps.vga"
    $pattern = -join $(for ($i=1; $i -lt 4000; $i+=2) {
        switch ($cells[$i]) { 48 { 'a' } 80 { 'b' } default { '.' } }
    })
    if (!$pattern.Contains('abababababababab')) { throw "Granted drawing missing in VGA memory" }
    foreach ($cmd in @('compile','spawn','run')) {
        $null = Invoke-Guest "$cmd cap_vga.vlang" @($denied)
    }
    $null = Invoke-Guest 'run --cap=none fib.vlang' @('CapabilityDenied: kprint requires print; granted none')
    $null = Invoke-Guest 'run --cap=unknown fib.vlang' @('Invalid --cap')
    Write-Host "PASS Phase 6A denial, explicit grant, VGA output and cache isolation. Log: $log"
    $null = Invoke-Guest 'inspect bounds_bench.vlang' @('Bounds: 2 accesses, 2 eliminated, 0 retained','interval=\[0,15\]','LoadArrUnchecked','StoreArrUnchecked')
    $null = Invoke-Guest 'inspect --no-opt bounds_bench.vlang' @('Bounds: 2 accesses, 0 eliminated, 2 retained','LoadArrChecked','StoreArrChecked')
    $null = Invoke-Guest 'inspect bounds_trap.vlang' @('Bounds: 1 accesses, 0 eliminated, 1 retained')
    $null = Invoke-Guest 'run bounds_trap.vlang' @('Task fault bounds_trap.vlang:.*Bounds')
    $null = Invoke-Guest 'run bounds_bench.vlang' @('(?m)^136\r?$','Finished bounds_bench')
    Write-Host "PASS Phase 6B analysis, checked trap, optimized execution and paired benchmark. Log: $log"
    $null = Invoke-Guest 'compile native_sum.vlang' @('Compiled native_sum')
    $null = Invoke-Guest 'write mathfault.vlang fn main(){kprint(9223372036854775807- -1);}' @('Wrote')
    $null = Invoke-Guest 'compile mathfault.vlang' @('Compiled')
    $before = Invoke-Guest 'mem' @('JIT frames in use: 0 / 512')
    $null = Invoke-Guest 'run --jit native_sum.vlang' @('(?m)^136\r?$','Finished native_sum.vlang \(JIT\)')
    $null = Invoke-Guest 'run --jit --cap=none native_sum.vlang' @('CapabilityDenied')
    $null = Invoke-Guest 'run --jit infinite.vlang' @('native task fault: OutOfGas')
    $null = Invoke-Guest 'run --jit mathfault.vlang' @('native task fault: Overflow')
    $null = Invoke-Guest 'run --jit bounds_bench.vlang' @('(?m)^136\r?$','Finished bounds_bench.vlang')
    $null = Invoke-Guest 'wxtest write' @('sealed write fault address=0x[0-9a-f]+ error=0x3 .*CAUSED_BY_WRITE','PASS wxtest write recovered')
    $null = Invoke-Guest 'wxtest exec' @('unsealed execute fault address=0x[0-9a-f]+ error=0x11 .*INSTRUCTION_FETCH','PASS wxtest exec recovered')
    $after = Invoke-Guest 'mem' @('JIT frames in use: 0 / 512')
    if ([regex]::Match($before,'Heap \d+ used').Value -ne [regex]::Match($after,'Heap \d+ used').Value) {
        throw "JIT heap reclamation failed. See $log"
    }
    Write-Host "PASS Phase 6C W^X hardware faults, recovery, native execution, gas and frame reclamation. Log: $log"
    $audit = Invoke-Guest 'tcb' @('TCB audit','TCB share:')
    $total = 0
    foreach ($crate in @('hal','common','compiler','kernel')) {
        $row = [regex]::Match($audit,"(?m)^$crate (\d+) (\d+) (\d+)\r?$")
        if (!$row.Success) { throw "Missing audit row for $crate" }
        $loc = [int]$row.Groups[1].Value
        $unsafeSites = [int]$row.Groups[2].Value + [int]$row.Groups[3].Value
        if ($loc -le 0) { throw "Empty audit row for $crate" }
        if ($crate -eq 'hal') {
            $halLoc = $loc
            if ($unsafeSites -eq 0 -or !$audit.Contains("HAL unsafe blocks + unsafe fn: $unsafeSites")) {
                throw "Invalid HAL unsafe total"
            }
        } elseif ($unsafeSites -ne 0) { throw "Unexpected unsafe site in $crate" }
        $total += $loc
    }
    $share = (100.0 * $halLoc / $total).ToString('F2',[Globalization.CultureInfo]::InvariantCulture)
    if (!$audit.Contains("TCB share: $share%") -or !$audit.Contains("total $total LOC")) {
        throw "Inconsistent TCB totals"
    }
    Write-Host "PASS Phase 7A TCB audit. Log: $log"
} finally {
    if ($p -and !$p.HasExited) {
        $p.StandardInput.WriteLine("quit")
        $p.StandardInput.Flush()
        if (!$p.WaitForExit(3000)) { $p.Kill() }
    }
    Pop-Location
}
