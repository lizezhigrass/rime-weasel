Dim shell, appData, pyScript
Set shell = CreateObject("WScript.Shell")
appData = shell.ExpandEnvironmentStrings("%APPDATA%")
pyScript = appData & "\Rime\lua\ai_buffer_daemon.py"
shell.Run "pythonw.exe """ & pyScript & """ --settings", 0, False
