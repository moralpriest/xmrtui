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

# 1 Wallet: linger so balance, activity, fiat, and sync status are easy to read
Sleep 4s

# 2 Send
Type "2"
Sleep 1.8s
Escape
Sleep 300ms

# 3 Receive: subaddress + terminal QR
Type "3"
Sleep 2.2s

# 4 Swap
Type "4"
Sleep 1.8s
Escape
Sleep 300ms

# 5 Outputs
Type "5"
Sleep 1.8s

# 6 Node
Type "6"
Sleep 2s

# 7 Local (embedded Cuprate node)
Type "7"
Sleep 1.8s

# 8 Miner
Type "8"
Sleep 1.8s

# Slash command palette: browse options
Type "/"
Sleep 800ms
Down
Sleep 450ms
Down
Sleep 450ms
Down
Sleep 450ms
Down
Sleep 450ms
Down
Sleep 450ms
Escape
Sleep 400ms

# Live theme switcher
Type "/theme"
Enter
Sleep 800ms
Down
Sleep 600ms
Down
Sleep 600ms
Down
Sleep 600ms
Escape
Sleep 600ms

# Back to 1 Wallet for a clean loop
Type "1"
Sleep 2.5s

# Cleanly exit so no wallet lock is left behind
Hide
Type "q"
Sleep 500ms
