# Stash from staging: W asks for a name and what to take; a new file
# that is not staged stays.
# setup: printf '\n    def clear(self):\n        self.lines = []\n' >> shop/cart.py
# setup: git add shop/cart.py
# setup: sed -i 's/"price": 7.5/"price": 7.9/' shop/routes.py
# setup: echo "ideas for the coupon codes" > notes.txt
Type "s"
Sleep 2000ms
Type "W"
Sleep 800ms
Type "coupon codes, half done"
Sleep 700ms
Screenshot stash-popup.png
Sleep 700ms
Enter
Sleep 1800ms
Screenshot stash-done.png
Sleep 700ms
