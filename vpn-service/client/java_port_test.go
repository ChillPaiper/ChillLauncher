package client

import "testing"

func TestJavaPort(t *testing.T) {
	own := map[string]bool{"42": true, "43": true}
	row := "0: 00000000:3039 remote 0A q t r u s 42\n"
	six := "1: 00000000000000000000000000000000:63DD remote 0A q t r u s 43\n"
	ignore := "2: 0100007F:63DD remote 0A q t r u s 43\n3: 00000000:63DD remote 0A q t r u s 56\n"
	for _, tc := range []struct {
		a, b string
		want uint16
	}{
		{row, ignore, 12345}, {row, six, 25565}, {ignore, "", 0},
		{row, "1: 01000A0A:303A remote 0A q t r u s 43", 0},
		{"bad\n", "0: 00000000:3039 remote 01 q t r u s 42", 0},
	} {
		if got := javaPort(own, tc.a, tc.b); got != tc.want {
			t.Errorf("got %d, want %d", got, tc.want)
		}
	}
}
