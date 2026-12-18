import { currentUser, fillInstalls, mountHeader } from './shell.js';

fillInstalls();
currentUser()
  .catch(() => null)
  .then((me) => mountHeader(me));
