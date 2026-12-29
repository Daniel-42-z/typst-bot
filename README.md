# Typst Bot

A Discord bot that renders Typst code.

Built with poise so it has all the goodies like edit tracking, typing status, and automatic help generation.

## Hosting

The bot uses two binaries:

- `bot`: connects to Discord and processes messages
- `worker`: receives requests, interacts with Typst, responds

`bot` will automatically spawn `worker`, so you only need to run `bot`.

To set up the working environment, create a directory with the following items:

- `worker`: The worker binary, copied/hardlinked from the target directory after building. If you put the worker somewhere else, you can set `TYPST_BOT_WORKER_PATH` to it.
- `bot`: The bot binary, copied/hardlinked from the target directory after building. (This doesn't need to be in this directory, but having everything in one place simplifies things.)
- `db.sqlite`: You can just `touch` this, but the bot needs to be able to write to it.
- `fonts` (optional): Drop custom `.ttf`, `.otf`, `.ttc`, or `.otc` font files (including in subdirectories) here to make them available alongside and taking precedence over the built-in `typst-assets` fonts.

To run, CD into this directory, set `DISCORD_TOKEN` to your bot token, set `CACHE_DIRECTORY` and `DB_PATH` to suitable locations, and run the `bot` binary (not the `worker` binary that's also in the directory).

### Configuration

Optionally, create a `config.toml` file in the working directory (or set `CONFIG_PATH` to its path) to customize the default `page_size`, default `theme`, a multiline custom Typst `preamble` that is prepended before the page size and theme rules, and an optional `fonts_dir` path for custom fonts. See `config.example.toml` for an example.

If no config file is present and `CONFIG_PATH` is unset, the bot uses its built-in defaults (`page_size = "preview"`, `theme = "dark"`, empty custom `preamble`, and `./fonts` if it exists). If `CONFIG_PATH` is set to a missing or invalid file, or if `fonts_dir` is explicitly set to a missing or non-directory path, startup fails immediately with an error.

Custom fonts are loaded recursively (following symlinks) once at worker startup. Restart the bot or container to pick up font changes. Corrupt font files are skipped with a warning on `stderr`, and the total loaded custom font face count is logged to `stderr`.

### Docker

There is a `Dockerfile` and `docker-compose.yml` for running the bot inside a Docker container.

To set up the bot with Docker, create a `discord_token.txt` file containing your bot token and start the container with `docker compose up -d`. Custom fonts placed in `./fonts` on the host are mounted read-only into `/bot/fonts` inside the container.

### Public Instance

Here is a link you can use to invite a public instance run by [@frozolotl](https://github.com/frozolotl): https://discord.com/oauth2/authorize?client_id=1183804211264225301&permissions=3072&scope=bot

Note: the bot may be limited from joining more servers because we require the message content (since slash commands don't support code blocks) and Discord denied verification, so we are limited to 100 servers. Accordingly, we request that you remove the bot from your servers if you are not using it anymore.

### Is it safe to host? Is it true that Typst allows arbitrary code execution?

Typst is fundamentally a sandboxed, interpreted language so there is no such thing as "arbitrary code execution".
However, Typst documents/code can access the host environment in a limited capacity.
In CLI usage, documents can read files (e.g., images) inside the project directory and download packages from the typst packages repo.
For the bot, only the latter is allowed. Resource exhaustion and DOS attacks are also somewhat addressed with timeouts and automatic restarting on crash.
If you are paranoid, I suggest to set up adequate sandboxing on the host (which you should do for everything anyway) -- for example with Docker or systemd sandboxing.

## Privacy Policy (for Discord)

The bot does not log or store message content in any way -- message content is only read once to execute the contained Typst code.
The Discord framework we use, poise/serenity, saves message IDs for a short time period (about an hour) in volatile storage, in order to react to edited or deleted messages. When the bot restarts these data are not retained.

## License

AGPL. Use `@typst-bot source` to get a link to the source from deployments of the bot.
