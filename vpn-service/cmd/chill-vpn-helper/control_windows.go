package main

import (
 "encoding/binary"
 "errors"
 "os"
 "strings"
 "unsafe"

 "golang.org/x/sys/windows"
)

func secureStartup()error{
    return windows.SetDefaultDllDirectories(windows.LOAD_LIBRARY_SEARCH_SYSTEM32)
}

func bootstrapFromLauncher(path string,pid uint32)(bootstrap,error) {
 const prefix=`\\.\pipe\ChillLauncher-VPN-`
 suffix,ok:=strings.CutPrefix(path,prefix)
 if !ok||len(suffix)!=32|| strings.Trim(suffix,"0123456789abcdef")!="" {return bootstrap{},errors.New("invalid control pipe")}
 ptr,err:=windows.UTF16PtrFromString(path)
 if err!=nil{return bootstrap{},err}
 // Never permit a user-level pipe server to impersonate the UAC helper.
 h,err:=windows.CreateFile(ptr,windows.GENERIC_READ|windows.GENERIC_WRITE,0,nil,windows.OPEN_EXISTING,windows.SECURITY_SQOS_PRESENT|windows.SECURITY_IDENTIFICATION,0)
 if err!=nil{return bootstrap{},err}
 f:=os.NewFile(uintptr(h),path)
 defer f.Close()
 var owner uint32
 if windows.GetNamedPipeServerProcessId(h,&owner)!=nil || owner!=pid {return bootstrap{},errors.New("unverified launcher pipe")}
 cfg,err:=readBootstrap(f)
 if err!=nil{return bootstrap{},err}
 _,err=f.Write([]byte{1})
 return cfg,err
}

var tcpTable=windows.NewLazySystemDLL("iphlpapi.dll").NewProc("GetExtendedTcpTable")

// Query the still-open listener: the launcher need not have accepted our
// connection yet. Only IPv4 listeners with owner PIDs are requested.
func launcherOwnsListener(pid uint32, port uint16)bool{
 const listeners=3 // TCP_TABLE_OWNER_PID_LISTENER
 var size uint32 = 4096
 for i:=0;i<4 && size>0 && size<=16<<20;i++ {
    buf:=make([]byte,size)
    code,_,_:=tcpTable.Call(uintptr(unsafe.Pointer(&buf[0])),uintptr(unsafe.Pointer(&size)),0,windows.AF_INET,listeners,0)
    if code==uintptr(windows.ERROR_INSUFFICIENT_BUFFER){continue}
    if code!=0||size>uint32(len(buf)){return false}
    return hasListener(buf[:size],pid,port)
 }
 return false
}

func hasListener(buf []byte,pid uint32,port uint16)bool{
 // MIB_TCPTABLE_OWNER_PID: count followed by 6-DWORD MIB_TCPROW_OWNER_PID entries.
 if len(buf)<4{return false}
 n:=binary.LittleEndian.Uint32(buf)
 if n>uint32((len(buf)-4)/24){return false}
 for row:=buf[4:]; n>0;n-- {
  if binary.LittleEndian.Uint32(row)==2 && [4]byte(row[4:8])==[4]byte{127,0,0,1} &&
      binary.BigEndian.Uint16(row[8:10])==port && binary.LittleEndian.Uint32(row[20:24])==pid {return true}
  row=row[24:]
 }
 return false
}
