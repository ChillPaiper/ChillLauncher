package main

import (
	"os"
	"syscall"
)

func lockCache(path string) (*os.File, error) {
	file, e := os.Open(path)
	if e != nil {
		return nil, e
	}
	if e = syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); e != nil {
		file.Close()
		return nil, e
	}
	return file, nil
}

func freeSpace(path string) (int64, error) {
	var s syscall.Statfs_t
	e := syscall.Statfs(path, &s)
	return int64(s.Bavail) * int64(s.Bsize), e
}
