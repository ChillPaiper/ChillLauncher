//go:build !windows

package client

import "context"

func listeningJavaPort(context.Context) uint16 { return 0 }
