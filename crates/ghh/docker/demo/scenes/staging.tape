# Uncommitted work: row 0, staging with its counters, the message
# editor and its help, the commit.
# setup: sed -i 's/"price": 7.5/"price": 7.9/' shop/routes.py
# setup: printf '\n    def clear(self):\n        self.lines = []\n' >> shop/cart.py
# setup: git add shop/cart.py
# setup: echo "ideas for the coupon codes" > notes.txt
Type "g"
Sleep 800ms
Screenshot uncommitted-row.png
Type "s"
Sleep 2000ms
Screenshot staging.png
Down
Sleep 300ms
Space
Sleep 1000ms
Enter
Sleep 800ms
Type "Cart: clear() and a new price"
Enter
Enter
Type "Typed in the message editor of ghh."
Sleep 700ms
Screenshot message-editor.png
Escape
Sleep 500ms
Type "?"
Sleep 1000ms
Screenshot message-editor-help.png
Escape
Sleep 500ms
Enter
Sleep 900ms
Screenshot commit-confirm.png
Enter
Sleep 1500ms
