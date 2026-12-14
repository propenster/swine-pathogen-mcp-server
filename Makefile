.PHONY: check test build preview deploy fmt
check:   ; cargo clippy --workspace --all-targets -- -D warnings
test:    ; cargo test --workspace
fmt:     ; cargo fmt --all
build:   ; cargo build --release --workspace
preview: ; python3 scripts/build_preview.py && echo "open web/preview.html"
deploy:  ; cd deploy && docker compose up -d --build
