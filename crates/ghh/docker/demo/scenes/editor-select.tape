# Text that is typed can be selected: in the message editor and in the
# one-line fields. The recorder has no mouse and no Shift with a bare
# arrow; Ctrl+Shift+Left selects by word.
Type "e"
Sleep 1200ms
Enter
Sleep 1200ms
Ctrl+Shift+Left
Sleep 300ms
Ctrl+Shift+Left
Sleep 300ms
Ctrl+Shift+Left
Sleep 1000ms
Screenshot editor-select.png
# Drop the selection, to view mode, leave the editor.
Escape
Sleep 300ms
Escape
Sleep 300ms
Escape
Sleep 700ms
Down
Sleep 500ms
Ctrl+Shift+Left
Sleep 1000ms
Screenshot input-select.png
Escape
Sleep 700ms
