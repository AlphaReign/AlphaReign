# One place for the commands used while building AlphaReign.

.PHONY: build release web install dev-server dev-web test lint fmt clean

# Front end first: the binary embeds web/dist.
build: web
	cargo build

release: web
	cargo build --release

web:
	cd web && npm ci && npm run build

# Build the program as it is released, put it in its own folder and start it there, as a person
# who downloaded it would. It keeps data/ and media/ in that folder. Another folder:
# make install INSTALL_DIR=/srv/alphareign
INSTALL_DIR ?= $(HOME)/alphareign

install: release
	mkdir -p "$(INSTALL_DIR)"
	# One that runs from that exact path is stopped first (bounded wait, no regex metacharacters).
	@TARGET="$(INSTALL_DIR)/alphareign"; \
	PIDS=$$(ps -axo pid=,args= | awk -v t="$$TARGET" '$$2 == t { print $$1 }'); \
	if [ -n "$$PIDS" ]; then \
		kill -TERM $$PIDS 2>/dev/null || true; \
		i=0; \
		while [ $$i -lt 225 ]; do \
			ALIVE=$$(ps -axo pid=,args= | awk -v t="$$TARGET" '$$2 == t { print $$1 }'); \
			[ -z "$$ALIVE" ] && break; \
			sleep 0.2; \
			i=$$((i + 1)); \
		done; \
	fi
	# Copied beside the old one and then put in its place, so that one that runs is not written over.
	cp target/release/alphareign "$(INSTALL_DIR)/alphareign.new"
	mv -f "$(INSTALL_DIR)/alphareign.new" "$(INSTALL_DIR)/alphareign"
	exec "$(INSTALL_DIR)/alphareign"

# Run the back end for development on the default port, with data in ./data and media in ./media.
dev-server:
	cargo run -- --data-dir data --media-dir "$(or $(AR_MEDIA_DIR),media)" --host 127.0.0.1

# Run the Vite dev server; it proxies /api and /stream to the back end on port 8282.
dev-web:
	cd web && npm run dev

test:
	cargo test --workspace
	cd web && npx tsc -b && npm test

lint:
	cargo fmt --check
	cargo clippy --workspace --all-targets -- -D warnings
	cd web && npx oxlint

fmt:
	cargo fmt

clean:
	cargo clean
	rm -rf web/dist web/node_modules
