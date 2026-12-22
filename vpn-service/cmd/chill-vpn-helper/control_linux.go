package main

import (
 "bufio"
 "errors"
 "fmt"
 "io"
 "os"
 "strconv"
 "strings"
)

func secureStartup()error{return nil}

func bootstrapFromLauncher(pipe string,pid uint32)(bootstrap,error){
 if pipe!="" || uint32(os.Getppid())!=pid{return bootstrap{},errors.New("unexpected launcher parent")}
 defer os.Stdin.Close()
 return readBootstrap(os.Stdin)
}

func launcherOwnsListener(pid uint32, port uint16)bool{
 if uint32(os.Getppid())!=pid{return false}
 tcp,err:=os.Open("/proc/net/tcp")
 if err!=nil{return false}
 defer tcp.Close()
 local:=fmt.Sprintf("0100007F:%04X",port)
 uid:=strconv.Itoa(os.Getuid())
 s:=bufio.NewScanner(io.LimitReader(tcp,16<<20))
 for s.Scan(){
   cols:=strings.Fields(s.Text())
   if len(cols)<10 || cols[1]!=local || cols[3]!="0A" || cols[7]!=uid {continue}
   dir:=fmt.Sprintf("/proc/%d/fd/",pid)
   entries,err:=os.ReadDir(dir)
   if err!=nil{return false}
   for _,entry:=range entries{
      target,err:=os.Readlink(dir+entry.Name())
      if err==nil && target=="socket:["+cols[9]+"]" {return true}
   }
   return false
 }
 return false
}
