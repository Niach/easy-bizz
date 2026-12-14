#!/usr/bin/env bash
# Checks the IMAP client against a real Dovecot in a throw-away container:
# runs the ignored tests in tests/imap.rs and, with --app, of the desktop app
# (set up, fetch, restart, fetch again), then checks that the mailbox is
# byte for byte what it was (no flag set, nothing moved). Needs docker,
# openssl and python3. Everything is synthetic and local.
set -euo pipefail
cd "$(dirname "$0")/../../.."
work=$(mktemp -d)
name="imap-test-$$"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work" 2>/dev/null || true' EXIT

openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=localhost \
  -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE \
  -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null

cat >"$work/run.sh" <<'IN'
set -e
apk add --no-cache dovecot >/dev/null
adduser -D -u 1500 vmail
cp /in/cert.pem /in/key.pem /etc/dovecot/
cat >/etc/dovecot/users <<'U'
rechnung@muster.example:{PLAIN}app "pässwort\ 1
U
cat >/etc/dovecot/dovecot.conf <<C
$(dovecot --version | awk '{split($1,v,"."); if (v[1]>2||v[2]>3) print "dovecot_config_version = " $1 "\ndovecot_storage_version = " $1}')
protocols = imap
log_path = /dev/stderr
C
if dovecot --version | grep -q '^2\.3'; then
cat >>/etc/dovecot/dovecot.conf <<'C'
ssl = required
ssl_cert = </etc/dovecot/cert.pem
ssl_key = </etc/dovecot/key.pem
mail_location = maildir:/srv/mail
passdb {
  driver = passwd-file
  args = /etc/dovecot/users
}
userdb {
  driver = static
  args = uid=1500 gid=1500 home=/srv/home
}
C
else
cat >>/etc/dovecot/dovecot.conf <<'C'
ssl = required
ssl_server_cert_file = /etc/dovecot/cert.pem
ssl_server_key_file = /etc/dovecot/key.pem
mail_driver = maildir
mail_path = /srv/mail
passdb passwd-file {
  passwd_file_path = /etc/dovecot/users
}
userdb static {
  fields {
    uid = 1500
    gid = 1500
    home = /srv/home
  }
}
C
fi
mkdir -p /srv/mail /srv/home
cp -r /in/folder "/srv/mail/.B&APw-ro"
chown -R vmail /srv
exec dovecot -F
IN

python3 -I - "$work" examples/extensions/imap-intake/fixtures/imap/rechnung-2026-101.xml <<'PY'
import pathlib, sys
from email.message import EmailMessage
work, xml = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]).read_bytes()
pdf = b"%PDF-1.4\nsynthetic\n%%EOF\n"
def mail(subject):
    m = EmailMessage()
    m["From"], m["To"], m["Subject"] = "a@lieferant.example", "rechnung@muster.example", subject
    m["Date"] = "Thu, 05 Nov 2026 10:30:00 +0100"
    return m
one = mail("Einzeln für uns")
one.set_content(xml, "application", "xml", filename="rechnung.xml")
text = mail("Nur Text")
text.set_content("kein Anhang")
mixed = mail("Gemischt")
mixed.set_content("Hallo")
mixed.add_alternative("<p>Hallo</p>", subtype="html")
mixed.add_attachment(b"PNG", "image", "png", filename="logo.png")
mixed.add_attachment(pdf, "application", "octet-stream", filename="Räder.pdf")
inner = mail("Innen")
inner.set_content("Hallo")
inner.add_attachment(pdf, "application", "pdf", filename="innen.pdf")
single = mail("Innen einzeln")
single.set_content(xml, "application", "xml", filename="einzeln.xml")
outer = mail("Weitergeleitet")
outer.set_content("siehe unten")
outer.add_attachment(inner)
outer.add_attachment(single)
new = work / "folder" / "cur"
for d in ("cur", "new", "tmp"):
    (work / "folder" / d).mkdir(parents=True)
(work / "folder" / "maildirfolder").touch()
for i, m in enumerate([one, text, mixed, outer]):
    (new / f"{1700000000 + i}.M{i}.test:2,").write_bytes(m.as_bytes())
PY
chmod -R a+rX "$work"

docker run -d --name "$name" -p 127.0.0.1::993 -v "$work:/in:ro" alpine:3 sh /in/run.sh >/dev/null
port=$(docker port "$name" 993 | head -n1 | sed 's/.*://')
for _ in $(seq 60); do
  openssl s_client -connect "127.0.0.1:$port" </dev/null 2>/dev/null | grep -q 'BEGIN CERT' && break
  sleep 1
done
if ! IMAP_TEST_PORT=$port IMAP_TEST_CA=$work/cert.pem \
  cargo test -p ext-runtime --test imap -- --ignored --nocapture; then
  docker logs "$name" 2>&1 | tail -20
  exit 1
fi
if [ "${1:-}" = --app ]; then
  IMAP_TEST_PORT=$port IMAP_TEST_CA=$work/cert.pem \
    cargo test -p easy-bizz-desktop --test shell -- --ignored --nocapture
fi
docker cp "$name:/srv/mail/.B&APw-ro/." "$work/after" >/dev/null
diff -r "$work/folder/cur" "$work/after/cur"
echo "the mailbox is unchanged"
