package main

import "net/url"

func httpQuery(s string) string { return url.QueryEscape(s) }
