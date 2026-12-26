# Parse the generated workbook with the OS XML reader. The Bun caller
# independently validates every entry's size and CRC before invoking this.
$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($env:TEXTFLOW_CHECK_WORKBOOK)

function Read-WorkbookPart([string]$Name) {
    $stream = $zip.GetEntry($Name).Open()
    try {
        $settings = [Xml.XmlReaderSettings]::new()
        $settings.DtdProcessing = [Xml.DtdProcessing]::Prohibit
        $settings.XmlResolver = $null
        $reader = [Xml.XmlReader]::Create($stream, $settings)
        try {
            $xml = [Xml.XmlDocument]::new()
            $xml.XmlResolver = $null
            $xml.Load($reader)
            return $xml
        } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
}

try {
    $book = Read-WorkbookPart "xl/workbook.xml"
    $links = Read-WorkbookPart "xl/_rels/workbook.xml.rels"
    $targets = @{}
    foreach ($link in $links.SelectNodes("//*[local-name()='Relationship']")) {
        $targets.Add($link.GetAttribute("Id"), $link.GetAttribute("Target"))
    }
    $counts = @{}
    foreach ($sheet in $book.SelectNodes("//*[local-name()='sheet']")) {
        $id = $sheet.GetAttribute("id", "http://schemas.openxmlformats.org/officeDocument/2006/relationships")
        $path = $targets[$id]
        if ($path.StartsWith("/")) { $path = $path.TrimStart("/") } else { $path = "xl/$path" }
        $data = Read-WorkbookPart $path
        $rows = $data.SelectNodes("//*[local-name()='sheetData']/*[local-name()='row']")
        $counts.Add($sheet.GetAttribute("name"), $rows.Count - 1)
    }
    [Console]::WriteLine(($counts | ConvertTo-Json -Compress))
} finally { $zip.Dispose() }
