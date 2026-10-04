// Package keepalive monitors the control connection independently of its packet writer.
package keepalive

import (
	"context"
	"time"
)

// Run waits for pong responses on a separate goroutine. A delayed pong must not
// pause game traffic queued for the same WebSocket. At most one ping is outstanding.
func Run(ctx context.Context, interval, timeout time.Duration, ping func(context.Context) error, failed func(error)) {
	ticker := time.NewTicker(interval)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			pingCtx, done := context.WithTimeout(ctx, timeout)
			err := ping(pingCtx)
			done()
			if err != nil {
				if ctx.Err() == nil {
					failed(err)
				}
				return
			}
		}
	}
}
