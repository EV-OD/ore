package hub

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"strings"

	"golang.org/x/crypto/argon2"
	"golang.org/x/crypto/scrypt"
	"golang.org/x/text/unicode/norm"
)

// ---- connection passwords: AES-256-GCM, "v1.<iv>.<tag>.<ciphertext>" in
// base64url, the same format the Next.js Hub wrote, so old rows still open.

type Sealer struct{ aead cipher.AEAD }

func NewSealer(b64key string) (*Sealer, error) {
	k, err := base64.StdEncoding.DecodeString(strings.TrimSpace(b64key))
	if err != nil || len(k) != 32 {
		return nil, errors.New("CONNECTION_KEY must be 32 bytes, base64 (openssl rand -base64 32)")
	}
	b, _ := aes.NewCipher(k)
	a, _ := cipher.NewGCM(b)
	return &Sealer{a}, nil
}

var b64u = base64.RawURLEncoding

func (s *Sealer) Seal(plain string) string {
	iv := make([]byte, 12)
	_, _ = rand.Read(iv)
	out := s.aead.Seal(nil, iv, []byte(plain), nil)
	body, tag := out[:len(out)-16], out[len(out)-16:]
	return "v1." + b64u.EncodeToString(iv) + "." + b64u.EncodeToString(tag) + "." + b64u.EncodeToString(body)
}

func (s *Sealer) Open(sealed string) (string, error) {
	p := strings.Split(sealed, ".")
	if len(p) != 4 || p[0] != "v1" {
		return "", errors.New("unknown secret format")
	}
	dec := func(x string) []byte { b, _ := b64u.DecodeString(strings.TrimRight(x, "=")); return b }
	iv, tag, body := dec(p[1]), dec(p[2]), dec(p[3])
	plain, err := s.aead.Open(nil, iv, append(body, tag...), nil)
	if err != nil {
		return "", errors.New("the saved password can't be opened with this CONNECTION_KEY: save the connection again")
	}
	return string(plain), nil
}

func sha256hex(s string) string { h := sha256.Sum256([]byte(s)); return hex.EncodeToString(h[:]) }

func token(n int) string {
	b := make([]byte, n)
	_, _ = rand.Read(b)
	return b64u.EncodeToString(b)
}

// ---- account passwords

const argonPrefix = "$argon2id$"

func hashPassword(pw string) string {
	salt := make([]byte, 16)
	_, _ = rand.Read(salt)
	const m, t, p = 19 * 1024, 2, 1
	k := argon2.IDKey([]byte(pw), salt, t, m, p, 32)
	return fmt.Sprintf("$argon2id$v=19$m=%d,t=%d,p=%d$%s$%s", m, t, p, base64.RawStdEncoding.EncodeToString(salt), base64.RawStdEncoding.EncodeToString(k))
}

// checkPassword reports whether pw matches; rehash is true for hashes
// written by the old Hub (better-auth scrypt), which should be replaced.
func checkPassword(hash, pw string) (ok, rehash bool) {
	if strings.HasPrefix(hash, argonPrefix) {
		var m, t uint32
		var p uint8
		parts := strings.Split(hash, "$")
		if len(parts) != 6 {
			return false, false
		}
		if _, err := fmt.Sscanf(parts[3], "m=%d,t=%d,p=%d", &m, &t, &p); err != nil {
			return false, false
		}
		salt, e1 := base64.RawStdEncoding.DecodeString(parts[4])
		want, e2 := base64.RawStdEncoding.DecodeString(parts[5])
		if e1 != nil || e2 != nil {
			return false, false
		}
		got := argon2.IDKey([]byte(pw), salt, t, m, p, uint32(len(want)))
		return subtle.ConstantTimeCompare(got, want) == 1, false
	}
	// better-auth: "<salt hex>:<key hex>", scrypt N=16384 r=16 p=1 over the
	// NFKC form, with the salt's hex text as the salt bytes
	salt, key, found := strings.Cut(hash, ":")
	if !found {
		return false, false
	}
	want, err := hex.DecodeString(key)
	if err != nil {
		return false, false
	}
	got, err := scrypt.Key([]byte(norm.NFKC.String(pw)), []byte(salt), 16384, 16, 1, len(want))
	if err != nil {
		return false, false
	}
	ok = subtle.ConstantTimeCompare(got, want) == 1
	return ok, ok
}
