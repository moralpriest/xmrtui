# Record the README hero demo GIF with:
#   PATH="$PWD/target/debug:$PATH" vhs demo.tape
Output assets/demo.gif

Set Shell "bash"
Set FontSize 15
Set Width 1200
Set Height 740
Set Theme "Catppuccin Mocha"
Set Padding 16
Set TypingSpeed 45ms
Set Framerate 24

# Launch cleanly into the wallet picker on testnet
Hide
Type "xmrtui"
Enter
Sleep 1.5s
Type "/network testnet"
Enter
Sleep 1s
Show

# Pick testnet_wallet and unlock
Sleep 800ms
Down
Sleep 350ms
Down
Sleep 350ms
Enter
Sleep 600ms
Type "test"
Enter
Sleep 2.5s

# Receive pane: subaddress + terminal QR
Type "3"
Sleep 2.2s

# Send pane
Type "2"
Sleep 1.6s
Escape
Sleep 300ms

# Swap pane
Type "4"
Sleep 1.8s
Escape
Sleep 300ms

# Node pane: curated nodes & Tor status
Type "6"
Sleep 2s

# Embedded local node (Cuprate) pane
Type "7"
Sleep 1.6s

# Live theme switcher via command palette
Type "/theme"
Enter
Sleep 900ms
Down
Sleep 650ms
Down
Sleep 650ms
Down
Sleep 650ms
Escape
Sleep 700ms

# Back to Wallet dashboard for a clean loop
Type "1"
Sleep 2s
