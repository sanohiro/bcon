.PHONY: build run shell test clean

# Build the Docker image
build:
	docker compose build

# Build inside the container
build-docker:
	docker compose run --rm bcon cargo build --release

# Run inside the container
run:
	docker compose run --rm bcon cargo run --release

# Open a shell in the container
shell:
	docker compose run --rm bcon bash

# Run in test mode
test:
	docker compose run --rm bcon cargo run --release -- --test

# Clean up
clean:
	docker compose down -v
	docker rmi bcon-bcon 2>/dev/null || true

# Rebuild when files change
watch:
	docker compose run --rm bcon cargo watch -x 'build --release'

# clippy
lint:
	docker compose run --rm bcon cargo clippy --release

# Format the source
fmt:
	docker compose run --rm bcon cargo fmt
