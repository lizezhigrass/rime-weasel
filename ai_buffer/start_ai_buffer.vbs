Dim shell, fso, appData, exePath, pyScript
Set shell = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
appData = shell.ExpandEnvironmentStrings("%APPDATA%")
exePath = appData & "\Rime\lua\ai_buffer_daemon.exe"
pyScript = appData & "\Rime\lua\ai_buffer_daemon.py"
If fso.FileExists(exePath) Then
    shell.Run """" & exePath & """", 0, False
Else
    shell.Run "pythonw.exe """ & pyScript & """", 0, False
End If
