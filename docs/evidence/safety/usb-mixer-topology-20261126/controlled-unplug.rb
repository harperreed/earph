# ABOUTME: Removes the selected synthetic DAC after both read-only mixer handles report their values.
# ABOUTME: Keeps the control socket private and allows only handshake, topology inspection and one device removal.
require 'socket'
require 'json'
require 'timeout'
require 'fileutils'
require 'digest'
File.umask(0077)
Dir.chdir(__dir__)
run=ARGV.fetch(0)
raise 'use a fresh simple run name' unless run.match?(/\A[a-z0-9-]{1,20}\z/)
Dir.mkdir(run,0700)
dir=File.expand_path(run)
socket=File.join(dir,'control.sock')
serial=File.join(dir,'guest.serial')
log=File.open(File.join(dir,'qemu.log'),'wx')
argv=['taskset','-c','7','qemu-system-x86_64',
  '-machine','q35,accel=kvm','-cpu','host,vmx=off,svm=off','-smp','1','-m','640M','-nodefaults','-no-user-config',
  '-display','none','-monitor','none','-parallel','none','-nic','none','-no-reboot','-audiodev','none,id=discard',
  '-device','qemu-xhci,id=bus','-device','usb-audio,id=dac-a,bus=bus.0,port=1,serial=EARPH-SYNTH-A,audiodev=discard',
  '-device','usb-audio,id=dac-b,bus=bus.0,port=2,serial=EARPH-SYNTH-B,audiodev=discard','-qmp',"unix:#{socket},server=on,wait=off",
  '-serial',"file:#{serial}",'-kernel','vmlinuz','-initrd','initramfs.cpio.gz','-append','console=ttyS0 quiet panic=-1 rdinit=/init']
pid=Process.spawn(*argv,in:File::NULL,out:log,err:log)
finished=false
packets=[]
begin
  Timeout.timeout(90) do
    until File.socket?(socket)
      raise 'guest exited before QMP' if File.exist?(serial) && File.read(serial).match?(/USB_GUEST_EXIT=|Kernel panic/)
      sleep 0.03
    end
    UNIXSocket.open(socket) do |qmp|
      qmp.sync=true
      recv=lambda do
        value=JSON.parse(qmp.readline)
        packets << value
        value
      end
      raise 'QMP greeting missing' unless recv.call.key?('QMP')
      request=lambda do |payload,id|
        packets << payload.merge('id'=>id)
        qmp.puts(JSON.generate(packets.last))
        reply=recv.call until reply && reply['id']==id
        raise reply.inspect unless reply.key?('return')
        reply['return']
      end
      request.call({'execute'=>'qmp_capabilities'},'hello')
      until File.exist?(serial) && File.read(serial).include?('OBSERVE_UNPLUG_NOW')
        raise 'guest ended before removal' if File.exist?(serial) && File.read(serial).match?(/USB_GUEST_EXIT=|Kernel panic/)
        sleep 0.03
      end
      tree=request.call({'execute'=>'qom-list','arguments'=>{'path'=>'/machine/peripheral'}},'before')
      %w[dac-a dac-b].each { |d| raise 'unexpected topology' unless tree.any? { |p| p['name']==d && p['type']=='child<usb-audio>' } }
      request.call({'execute'=>'device_del','arguments'=>{'id'=>'dac-a'}},'unplug-a')
      until packets.any? {|p| p['event']=='DEVICE_DELETED' && p.dig('data','device')=='dac-a' }
        recv.call
      end
      remaining=request.call({'execute'=>'qom-list','arguments'=>{'path'=>'/machine/peripheral'}},'after')
      raise 'wrong remaining DAC' unless remaining.any?{|p|p['name']=='dac-b'} && remaining.none?{|p|p['name']=='dac-a'}
    end
    _,status=Process.wait2(pid)
    finished=true
    raise status.inspect unless status.success?
    text=File.read(serial).delete("\r").lines(chomp:true)
    raise 'guest read failed' unless %w[MIXER_READBACK_EXIT=0 USB_GUEST_EXIT=0].all? {|v| text.include?(v)}
  end
ensure
  File.write(File.join(dir,'qmp.json'),JSON.pretty_generate(packets))
  if !finished
    begin
      dead=Process.waitpid(pid,Process::WNOHANG)
      unless dead
        Process.kill('TERM',pid)
        Process.waitpid(pid)
      end
    rescue Errno::ECHILD, Errno::ESRCH
    end
  end
  log.close
end
puts "guest serial #{Digest::SHA256.file(serial).hexdigest}"
