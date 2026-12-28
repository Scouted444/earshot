#!/bin/bash
# Renders the opening animation (32 frames), the headphones still and the icon art.
cd "$(dirname "$0")"; mkdir -p out ../assets/art
N=32
for i in $(seq 0 $((N-1))); do
 read L R < <(python3 -c "
t=$i/($N-1)
def s(a,b,x):
    x=max(0,min(1,(x-a)/(b-a)));return 1-(1-x)**3 if x<1 else 1
def e(a,b,x):
    x=max(0,min(1,(x-a)/(b-a)));return x*x*x*(x*(6*x-15)+10)
print(1.75*e(0,.66,t), .5*(s(.30,1,t)+e(.30,1,t)))")
 ./render 0 720 450 3 $L $R 0 out/c$(printf %02d $i).pam
 convert out/c$(printf %02d $i).pam out/c.png; cwebp -quiet -q 84 -alpha_q 90 -m 6 -exact out/c.png -o ../assets/art/case$(printf %02d $i).webp
done
./render 1 720 450 4 0 0 0 out/h.pam; convert out/h.pam out/h.png; cwebp -quiet -q 86 -alpha_q 92 -m 6 out/h.png -o ../assets/art/head.webp
./render 2 512 512 4 0 0 0 out/i.pam; convert out/i.pam out/bud.png
