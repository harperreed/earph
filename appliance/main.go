// ABOUTME: Runs the headless Music Assistant receiver and its private HTTPS interface.
// ABOUTME: Prints first-use phone access from the service account's local terminal.
package main

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"errors"
	"flag"
	"fmt"
	"log"
	"math/big"
	"net"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

func roomHost() string {
	name, _ := os.Hostname()
	name, _, _ = strings.Cut(name, ".")
	if name == "" {
		return "localhost"
	}
	return name + ".local"
}

func certificate(dir string) (tls.Certificate, error) {
	bundle, err := privateFile(filepath.Join(dir, "https.pem"), func() ([]byte, error) {
		key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		if err != nil {
			return nil, err
		}
		serial, err := rand.Int(rand.Reader, new(big.Int).Lsh(big.NewInt(1), 128))
		if err != nil {
			return nil, err
		}
		now := time.Now()
		cert := x509.Certificate{SerialNumber: serial, Subject: pkix.Name{CommonName: roomHost()}, NotBefore: now.Add(-time.Hour), NotAfter: now.AddDate(5, 0, 0), DNSNames: []string{roomHost(), "localhost"}, KeyUsage: x509.KeyUsageDigitalSignature, ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth}}
		addresses, err := net.InterfaceAddrs()
		if err != nil {
			return nil, err
		}
		for _, a := range addresses {
			if address, ok := a.(*net.IPNet); ok {
				cert.IPAddresses = append(cert.IPAddresses, address.IP)
			}
		}
		der, err := x509.CreateCertificate(rand.Reader, &cert, &cert, &key.PublicKey, key)
		if err != nil {
			return nil, err
		}
		secret, err := x509.MarshalECPrivateKey(key)
		if err != nil {
			return nil, err
		}
		return append(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der}), pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: secret})...), nil
	})
	if err != nil {
		return tls.Certificate{}, err
	}
	return tls.X509KeyPair(bundle, bundle)
}

func run(args []string) error {
	if len(args) == 0 || (args[0] != "serve" && args[0] != "access") {
		return errors.New("usage: earph-room serve|access [-state DIRECTORY] [-listen HOST:PORT]")
	}
	flags := flag.NewFlagSet(args[0], flag.ContinueOnError)
	dir := flags.String("state", "/var/lib/earph-room", "private room directory")
	listen := flags.String("listen", ":8741", "HTTPS listen address")
	if err := flags.Parse(args[1:]); err != nil {
		return err
	}
	if flags.NArg() != 0 {
		return errors.New("unexpected positional arguments")
	}
	if err := privateDir(*dir); err != nil {
		return err
	}
	cert, err := certificate(*dir)
	if err != nil {
		return err
	}
	if args[0] == "access" {
		key, err := accessKey(*dir)
		if err != nil {
			return err
		}
		host, port, err := net.SplitHostPort(*listen)
		if err != nil {
			return err
		}
		if host == "" {
			host = roomHost()
		}
		fmt.Printf("Open this private link on your phone:\nhttps://%s/#key=%s\nCertificate SHA-256: %X\n", net.JoinHostPort(host, port), key, sha256.Sum256(cert.Certificate[0]))
		return nil
	}
	binary := os.Getenv("EARPH_BIN")
	if binary == "" {
		binary = "earph"
	}
	r, err := openRoom(*dir, binary)
	if err != nil {
		return err
	}
	ln, err := net.Listen("tcp", *listen)
	if err != nil {
		return err
	}
	defer ln.Close()
	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	if r.config.Wanted {
		if err := r.player.Join(r.config.Player); err != nil {
			r.player.update(PlayerState{Phase: "error", Message: err.Error()})
		}
	}
	defer func() {
		r.commands.Lock()
		defer r.commands.Unlock()
		r.player.Stop()
	}()
	done := make(chan struct{})
	go func() { defer close(done); r.observe(ctx) }()
	defer func() { cancel(); <-done }()
	srv := http.Server{
		Handler:           r.handler(),
		BaseContext:       func(net.Listener) context.Context { return ctx },
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       15 * time.Second,
		WriteTimeout:      25 * time.Second,
		IdleTimeout:       45 * time.Second,
		MaxHeaderBytes:    16 << 10,
		TLSConfig:         &tls.Config{Certificates: []tls.Certificate{cert}, MinVersion: tls.VersionTLS12},
	}
	drained := make(chan struct{})
	go func() {
		defer close(drained)
		<-ctx.Done()
		shutdown, stop := context.WithTimeout(context.Background(), 8*time.Second)
		defer stop()
		if err := srv.Shutdown(shutdown); err != nil {
			_ = srv.Close()
		}
	}()
	log.Printf("Earph Room listening on %s", ln.Addr())
	err = srv.ServeTLS(ln, "", "")
	cancel()
	<-drained
	if errors.Is(err, http.ErrServerClosed) {
		return nil
	}
	return err
}

func main() {
	if err := run(os.Args[1:]); err != nil {
		log.Fatal(err)
	}
}
