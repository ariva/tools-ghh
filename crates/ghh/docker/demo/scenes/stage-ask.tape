# Staging: `a` asks before untracked files go along. The changed files
# only is the selected answer; everything names the folder that holds
# most of the new files.
# setup: sed -i 's/"price": 7.5/"price": 7.9/' shop/routes.py
# setup: printf '\n    def clear(self):\n        self.lines = []\n' >> shop/cart.py
# setup: echo "ideas for the coupon codes" > notes.txt
# setup: mkdir -p build/obj && for n in $(seq 1 40); do echo "object $n" > build/obj/cart$n.o; done && echo "binary" > build/shop
Type "s"
Sleep 2000ms
Type "a"
Sleep 1200ms
Screenshot stage-ask.png
Down
Sleep 1000ms
Screenshot stage-ask-everything.png
Up
Sleep 500ms
Enter
Sleep 1500ms
Screenshot stage-ask-done.png
