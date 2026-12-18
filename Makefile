# Soniox CLI Makefile
#
# Install:  make install   (cargo install --path .)
# Sign:     make sign      (codesign ~/.cargo/bin/soniox with the stable
#                           self-signed identity below, so the macOS
#                           keychain entry survives rebuilds)
#
# Creating the self-signed cert (once, macOS):
#   1. Open Keychain Access > Certificate Assistant > Create a Certificate...
#   2. Name: soniox-cli (exactly), Identity Type: Self Signed Root,
#      Certificate Type: Code Signing; create it in the login keychain.
#   3. Run: make install && make sign
# The identity name in the sign recipe must match the certificate name.

.PHONY: install sign

install:
	cargo install --path .

sign:
	codesign --force -s "soniox-cli" ~/.cargo/bin/soniox
