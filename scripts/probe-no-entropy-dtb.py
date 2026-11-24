#!/usr/bin/env python3
"""Remove the generated rng-seed for a targeted no-entropy boot, never log bytes."""
from pathlib import Path
import struct
import sys
p=Path(sys.argv[1]);data=bytearray(p.read_bytes())
magic,total,structure,strings,_,_,_,_,string_size,struct_size=struct.unpack_from(">10I",data)
assert magic==0xd00dfeed and total<=len(data) and strings+string_size<=total and structure+struct_size<=total
cursor=structure;count=0
while cursor<structure+struct_size:
    token=struct.unpack_from(">I",data,cursor)[0];cursor+=4
    if token==1:
        cursor=(data.index(0,cursor)+4)&~3
    elif token==3:
        length,name=struct.unpack_from(">II",data,cursor);cursor+=8
        assert name<string_size and cursor+length<=structure+struct_size
        at=strings+name;end=data.index(0,at)
        if data[at:end]==b"rng-seed":
            data[cursor:cursor+length]=bytes(length);data[at]=ord('x');count+=1
        cursor=(cursor+length+3)&~3
    elif token in (2,4): pass
    elif token==9: break
    else: raise ValueError("invalid generated FDT token")
assert count==1
p.write_bytes(data)
print("Sanitized generated DTB: rng-seed removed, no seed bytes logged")
