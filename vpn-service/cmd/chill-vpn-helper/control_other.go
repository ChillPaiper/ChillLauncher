//go:build !windows && !linux

package main

import "errors"

func secureStartup() error {return errors.New("unsupported OS")}
func bootstrapFromLauncher(string,uint32)(bootstrap,error){return bootstrap{},errors.New("unsupported OS")}
func launcherOwnsListener(uint32,uint16)bool{return false}
