"""Isolate the read muxes and synchronous updates of the checked-in PRF."""
import hashlib
from pathlib import Path
import re
import sys

data = Path(sys.argv[1]).read_bytes().replace(b'\r\n', b'\n')
expected = '0d0fc82969fd85b0fff0b548a91d198ed950130483d9be7ba4bdfd2845c646a3'
if hashlib.sha256(data).hexdigest() != expected:
    sys.exit('Expected moinfra/limi at edf477a, soc/CoreNSCSCC.v')
lines = data.decode().splitlines()


def part(start, end):
    return '\n'.join(lines[start-1:end])


print('module RefPrf(input clk, rst, input [47:0] raddr, output [255:0] rdata,'
      'input [4:0] wen, input [29:0] waddr, input [159:0] wdata);')
print(part(5833, 5896))
reads = re.findall(r'case\((\w+)_address\)', part(11699, 12249))
writes = re.findall(r'= \((\w+)_valid &&', part(30305, 30314))
assert len(reads) == 8 and len(writes) == 5
for i, port in enumerate(reads):
    print(f'wire [5:0] {port}_address = raddr[{i}*6 +: 6];')
    print(f'reg [31:0] _zz_{port}_rsp;')
    print(f'wire [31:0] {port}_rsp; assign rdata[{i}*32 +: 32] = {port}_rsp;')
for i, port in enumerate(writes):
    print(f'wire {port}_valid = wen[{i}];')
    print(f'wire [5:0] {port}_address = waddr[{i}*6 +: 6];')
    print(f'wire [31:0] {port}_data = wdata[{i}*32 +: 32];')
    print(f'wire [63:0] _zz_{271+i};')
for name in re.findall(r'assign (when_PhysicalRegFile_l142\w*) =', part(30305, 30314)):
    print(f'wire {name};')
print(part(11699, 12249))
print(part(30297, 30314))
print('always @(posedge clk) begin if (rst) begin')
print(part(35044, 35107))
print('end else begin')
print(part(37582, 38551))
print('end end endmodule')
