# merge-lcov.awk — merge several lcov.info files into one (docs/testing-strategy.md §2).
#
# A line/branch is covered in the merged report if it is covered in at least
# one input report (max of the counts). Usage:
#   awk -F: -f scripts/merge-lcov.awk a.info b.info > merged.info
/^SF:/ { sf=$2; if (!(sf in files)) { files[sf]=1; order[++n]=sf } }
/^DA:/ { split($2,a,","); k=sf SUBSEP a[1]; if (!(k in da) || a[2]+0 > da[k]+0) da[k]=a[2]+0 }
/^BRDA:/ { split($2,a,","); c=(a[4]=="-")?0:a[4]+0; k=sf SUBSEP a[1] SUBSEP a[2] SUBSEP a[3]; if (!(k in brda) || c > brda[k]+0) brda[k]=c }
END {
  for (i=1; i<=n; i++) {
    f=order[i]
    print "SF:" f
    lf=0; lh=0
    for (k in da) { split(k,p,SUBSEP); if (p[1]==f) { print "DA:" p[2] "," da[k]; lf++; if (da[k]+0>0) lh++ } }
    print "LF:" lf; print "LH:" lh
    brf=0; brh=0
    for (k in brda) { split(k,p,SUBSEP); if (p[1]==f) { c=brda[k]+0; print "BRDA:" p[2] "," p[3] "," p[4] "," c; brf++; if (c>0) brh++ } }
    print "BRF:" brf; print "BRH:" brh
    print "end_of_record"
  }
}
