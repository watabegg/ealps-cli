$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.Windows.Forms
[Windows.Forms.Application]::EnableVisualStyles()
$form = [Windows.Forms.Form]::new()
$form.Text = 'ealps (unofficial) - ACSU login'
$form.StartPosition = 'CenterScreen'
$form.ClientSize = [Drawing.Size]::new(390, 245)
$inputs = @()
$labels = @('ACSU ID', 'Password', 'WisePoint (image password letters)')
for ($i = 0; $i -lt 3; $i++) {
    $label = [Windows.Forms.Label]::new()
    $label.Text = $labels[$i]
    $label.AutoSize = $true
    $label.Location = [Drawing.Point]::new(15, (12 + 60 * $i))
    $box = [Windows.Forms.TextBox]::new()
    $box.Location = [Drawing.Point]::new(15, (32 + 60 * $i))
    $box.Width = 350
    $box.UseSystemPasswordChar = $i -gt 0
    $inputs += $box
    $form.Controls.AddRange(@($label, $box))
}
$ok = [Windows.Forms.Button]::new()
$ok.Text = 'Login'
$ok.DialogResult = 'OK'
$ok.Location = [Drawing.Point]::new(290, 200)
$form.AcceptButton = $ok
$form.Controls.Add($ok)
if ($form.ShowDialog() -ne 'OK') { exit 1 }
foreach ($box in $inputs) { [Console]::WriteLine($box.Text) }
$form.Dispose()
