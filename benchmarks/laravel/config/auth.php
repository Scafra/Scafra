<?php

return [
    'defaults' => ['guard' => 'jwt', 'passwords' => 'users'],
    'guards' => ['jwt' => ['driver' => 'jwt']],
];
