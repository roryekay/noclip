param([string]$Title, [string]$TonePath, [int]$WindowLeft = 80, [int]$Seconds = 30)
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$fixtureForm = New-Object System.Windows.Forms.Form
$fixtureForm.Text = $Title
$fixtureForm.ClientSize = New-Object System.Drawing.Size(640, 360)
$fixtureForm.StartPosition = 'Manual'
$fixtureForm.Location = New-Object System.Drawing.Point($WindowLeft, 120)
$fixtureForm.BackColor = [System.Drawing.Color]::Black
$fixtureLabel = New-Object System.Windows.Forms.Label
$fixtureLabel.Text = $Title
$fixtureLabel.ForeColor = [System.Drawing.Color]::White
$fixtureLabel.Font = New-Object System.Drawing.Font('Consolas', 24)
$fixtureLabel.AutoSize = $true
$fixtureLabel.Location = New-Object System.Drawing.Point(30, 120)
$fixtureForm.Controls.Add($fixtureLabel)
$fixtureForm.Add_Paint({
    param($sender, $paintArgs)
    $paintArgs.Graphics.FillRectangle([System.Drawing.Brushes]::Red, 30, 250, 100, 60)
    $paintArgs.Graphics.FillRectangle([System.Drawing.Brushes]::Lime, 220, 250, 100, 60)
    $paintArgs.Graphics.FillRectangle([System.Drawing.Brushes]::Blue, 410, 250, 100, 60)
})
$fixtureClock = [System.Diagnostics.Stopwatch]::StartNew()
$fixtureTimer = New-Object System.Windows.Forms.Timer
$fixtureTimer.Interval = 33
$fixtureTimer.Add_Tick({
    $fixtureLabel.Left = 30 + [int](80 * (1 + [Math]::Sin($fixtureClock.Elapsed.TotalSeconds * 2)))
    if ($fixtureClock.Elapsed.TotalSeconds -gt $Seconds) { $fixtureForm.Close() }
})
$fixturePlayer = New-Object System.Media.SoundPlayer($TonePath)
$fixturePlayer.PlayLooping()
$fixtureTimer.Start()
[System.Windows.Forms.Application]::Run($fixtureForm)
$fixtureTimer.Stop()
$fixturePlayer.Stop()
$fixturePlayer.Dispose()
