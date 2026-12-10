#include <fcntl.h>
#include <stdlib.h>
#include <stdio.h>
#include <unistd.h>
int main(void) {
 char p[4096];const char *root=getenv("QUIPU_ALLOC_ROOT");
 snprintf(p,sizeof(p),"%s/alloc-start",root);int fd=open(p,O_WRONLY|O_CREAT,0600);close(fd);
 void *x=malloc(37);((volatile char *)x)[0]=1;
 snprintf(p,sizeof(p),"%s/alloc-stop",root);fd=open(p,O_WRONLY|O_CREAT,0600);close(fd);
 free(x);return 0;
}
