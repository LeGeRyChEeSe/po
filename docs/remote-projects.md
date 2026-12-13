# Projects on other machines

Po can work in a folder of another machine while the model stays on this PC.

## Over SSH

```bash
po remote user@server:~/project     # a ~/.ssh/config alias works too
po remote user@server:~/project -i ~/.ssh/id_ed25519
po remote list
po remote forget <name>
```

The files are read and written there, and commands run there. The server's key is shown and kept the
first time; if it changes later, Po refuses to connect.

## Network folders

From the phone app, **Projects → Import** also opens:

- a Windows share (SMB), used as a folder of this PC;
- FTP, FTPS and WebDAV folders. The session works on a local copy, fetched when it opens; your
  changes are sent back as you work. A file changed on the server meanwhile is never overwritten: its
  version is put beside yours as `name.server`. Plain FTP encrypts nothing: prefer FTPS.

## Keys and passwords

On Windows, keys and passwords are kept in the system's protected storage, never in the project or in
the session. On Linux and macOS, passwords are kept only until Po closes: use keys from `~/.ssh`
there. An **identity** groups a user with a key or a password under a name, to be reused for several
connections.
